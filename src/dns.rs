//! Built-in Nivora LAN DNS Server (inspired by MAMP PRO's NAMO).
//!
//! When enabled (`0.0.0.0:53` UDP + TCP), any computer, phone, or router on the LAN that points
//! its Primary DNS to this server automatically resolves every active custom domain managed in
//! Nivora (e.g. `www.mywebsite.test`, `mywebsite.test`, `myproject.test`) directly to
//! this server's LAN IPv4 address, while transparently forwarding all other domains (`google.com`,
//! corporate domains, etc.) to the network's upstream DNS servers.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use crate::config::Settings;
use crate::process::{hidden, run_capture};

#[derive(Clone, Debug)]
struct DnsTable {
    domains: HashSet<String>,
    lan_ips: Vec<Ipv4Addr>,
    upstreams: Vec<SocketAddr>,
}

pub struct DnsServer {
    port: u16,
    stop: Arc<AtomicBool>,
    table: Arc<RwLock<DnsTable>>,
}

impl DnsServer {
    /// Start the UDP + TCP DNS server on `0.0.0.0:port`.
    pub fn start(port: u16, settings: &Settings, lan_ips: &[String]) -> anyhow::Result<Self> {
        let udp = UdpSocket::bind(("0.0.0.0", port)).map_err(|e| {
            anyhow::anyhow!(
                "Cannot bind UDP port {port} ({e}). Another DNS service (Windows DNS / ICS / WSL) may be using port {port}."
            )
        })?;
        udp.set_read_timeout(Some(Duration::from_millis(400)))?;

        // TCP port 53 is optional fallback for large DNS packets; bind best-effort.
        let tcp = TcpListener::bind(("0.0.0.0", port)).ok();
        if let Some(t) = &tcp {
            let _ = t.set_nonblocking(true);
        }

        let table = Arc::new(RwLock::new(build_table(settings, lan_ips)));
        let stop = Arc::new(AtomicBool::new(false));

        // UDP listener loop
        {
            let stop_u = stop.clone();
            let table_u = table.clone();
            std::thread::Builder::new()
                .name("nivora-dns-udp".into())
                .spawn(move || run_udp_loop(udp, table_u, stop_u))
                .expect("spawn dns udp");
        }

        // TCP listener loop
        if let Some(tcp_listener) = tcp {
            let stop_t = stop.clone();
            let table_t = table.clone();
            std::thread::Builder::new()
                .name("nivora-dns-tcp".into())
                .spawn(move || run_tcp_loop(tcp_listener, table_t, stop_t))
                .expect("spawn dns tcp");
        }

        Ok(DnsServer { port, stop, table })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Hot-reload the domain table whenever hosts or LAN IPs change (zero downtime).
    pub fn update(&self, settings: &Settings, lan_ips: &[String]) {
        let next = build_table(settings, lan_ips);
        if let Ok(mut guard) = self.table.write() {
            *guard = next;
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for DnsServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn build_table(settings: &Settings, lan_ips: &[String]) -> DnsTable {
    let mut domains = HashSet::new();
    domains.insert("nivora.lan".to_string());
    for h in settings.enabled_hosts() {
        for n in settings.effective_host_names(h) {
            let clean = n.trim().trim_matches('.').to_lowercase();
            if !clean.is_empty()
                && clean != "localhost"
                && !clean.ends_with(".localhost")
                && clean.parse::<IpAddr>().is_err()
            {
                domains.insert(clean);
            }
        }
    }

    let parsed_ips: Vec<Ipv4Addr> = lan_ips
        .iter()
        .filter_map(|s| s.parse::<Ipv4Addr>().ok())
        .collect();

    let upstreams = detect_upstream_dns(&parsed_ips);
    DnsTable {
        domains,
        lan_ips: parsed_ips,
        upstreams,
    }
}

/// Detect real upstream IPv4 DNS servers from `ipconfig /all` (excluding loopback and our own IPs),
/// with Google (`8.8.8.8`) & Cloudflare (`1.1.1.1`) as reliable fallbacks.
fn detect_upstream_dns(own_ips: &[Ipv4Addr]) -> Vec<SocketAddr> {
    let mut out: Vec<SocketAddr> = Vec::new();
    if let Ok((true, text)) = run_capture(&mut hidden("ipconfig").arg("/all")) {
        let mut in_dns_block = false;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.contains("DNS Servers") {
                in_dns_block = true;
                if let Some((_, right)) = trimmed.split_once(':') {
                    push_upstream_candidate(right.trim(), own_ips, &mut out);
                }
            } else if in_dns_block {
                if trimmed.contains(':') && !trimmed.chars().next().is_some_and(|c| c.is_ascii_hexdigit()) {
                    // Reached the next `Field . . . : Value` row
                    in_dns_block = false;
                } else {
                    push_upstream_candidate(trimmed, own_ips, &mut out);
                }
            }
        }
    }
    for fb in [Ipv4Addr::new(8, 8, 8, 8), Ipv4Addr::new(1, 1, 1, 1)] {
        let sa = SocketAddr::from((fb, 53));
        if !out.contains(&sa) {
            out.push(sa);
        }
    }
    out
}

fn push_upstream_candidate(token: &str, own_ips: &[Ipv4Addr], out: &mut Vec<SocketAddr>) {
    let clean = token.split_whitespace().next().unwrap_or("");
    if let Ok(v4) = clean.parse::<Ipv4Addr>() {
        if !v4.is_loopback() && !v4.is_unspecified() && !own_ips.contains(&v4) {
            let sa = SocketAddr::from((v4, 53));
            if !out.contains(&sa) {
                out.push(sa);
            }
        }
    }
}

fn run_udp_loop(sock: UdpSocket, table: Arc<RwLock<DnsTable>>, stop: Arc<AtomicBool>) {
    let mut buf = [0u8; 2048];
    while !stop.load(Ordering::Relaxed) {
        let (len, src) = match sock.recv_from(&mut buf) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let pkt = buf[..len].to_vec();
        let cfg = match table.read() {
            Ok(g) => g.clone(),
            Err(_) => continue,
        };

        // Fast path: local Nivora domain (answered immediately on the listener thread in < 0.1 ms)
        if let Some(local_resp) = try_answer_local(&pkt, src.ip(), &cfg) {
            let _ = sock.send_to(&local_resp, src);
            continue;
        }

        // Forward non-Nivora queries concurrently so one slow upstream never blocks local queries.
        let reply_sock = match sock.try_clone() {
            Ok(s) => s,
            Err(_) => continue,
        };
        std::thread::spawn(move || {
            if let Some(resp) = forward_udp(&pkt, &cfg.upstreams) {
                let _ = reply_sock.send_to(&resp, src);
            }
        });
    }
}

fn run_tcp_loop(listener: TcpListener, table: Arc<RwLock<DnsTable>>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, src)) => {
                let cfg = match table.read() {
                    Ok(g) => g.clone(),
                    Err(_) => continue,
                };
                std::thread::spawn(move || handle_tcp_client(stream, src.ip(), &cfg));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn handle_tcp_client(mut stream: TcpStream, client_ip: IpAddr, cfg: &DnsTable) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut len_buf = [0u8; 2];
    if stream.read_exact(&mut len_buf).is_err() {
        return;
    }
    let msg_len = u16::from_be_bytes(len_buf) as usize;
    if !(12..=4096).contains(&msg_len) {
        return;
    }
    let mut pkt = vec![0u8; msg_len];
    if stream.read_exact(&mut pkt).is_err() {
        return;
    }
    let resp = try_answer_local(&pkt, client_ip, cfg).or_else(|| forward_udp(&pkt, &cfg.upstreams));
    if let Some(r) = resp {
        if let Ok(rlen) = u16::try_from(r.len()) {
            let _ = stream.write_all(&rlen.to_be_bytes());
            let _ = stream.write_all(&r);
        }
    }
}

/// Returns `Some(dns_response)` if the queried QNAME belongs to a Nivora-managed domain;
/// returns `None` if the query should be forwarded to upstream DNS.
fn try_answer_local(pkt: &[u8], client_ip: IpAddr, cfg: &DnsTable) -> Option<Vec<u8>> {
    if pkt.len() < 17 {
        return None;
    }
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    // Must be a standard query (QR=0, OPCODE=0) with at least 1 question.
    if (flags & 0x8000) != 0 || ((flags >> 11) & 0x0F) != 0 {
        return None;
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]);
    if qdcount == 0 {
        return None;
    }

    let (qname, qend) = parse_qname(pkt, 12)?;
    if qend + 4 > pkt.len() {
        return None;
    }
    if !cfg.domains.contains(&qname) {
        return None;
    }

    let qtype = u16::from_be_bytes([pkt[qend], pkt[qend + 1]]);
    let qclass = u16::from_be_bytes([pkt[qend + 2], pkt[qend + 3]]);
    let question_slice = &pkt[12..qend + 4];
    let rd = flags & 0x0100;
    // QR=1 (0x8000) | AA=1 (0x0400) | RD | RA=1 (0x0080), RCODE=0 (NOERROR)
    let resp_flags: u16 = 0x8480 | rd;

    let want_a = (qclass == 1 || qclass == 255) && (qtype == 1 || qtype == 255);
    let mut resp = Vec::with_capacity(12 + question_slice.len() + 16);
    resp.extend_from_slice(&pkt[0..2]); // Transaction ID
    resp.extend_from_slice(&resp_flags.to_be_bytes());
    resp.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT = 1
    resp.extend_from_slice(&(if want_a { 1u16 } else { 0u16 }).to_be_bytes()); // ANCOUNT
    resp.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT = 0
    resp.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT = 0
    resp.extend_from_slice(question_slice);

    if want_a {
        let ip = pick_best_ip(client_ip, &cfg.lan_ips);
        resp.extend_from_slice(&[0xC0, 0x0C]); // Name pointer to QNAME at offset 12
        resp.extend_from_slice(&1u16.to_be_bytes()); // TYPE = A (1)
        resp.extend_from_slice(&1u16.to_be_bytes()); // CLASS = IN (1)
        resp.extend_from_slice(&15u32.to_be_bytes()); // TTL = 15s
        resp.extend_from_slice(&4u16.to_be_bytes()); // RDLENGTH = 4
        resp.extend_from_slice(&ip.octets());
    }
    // Note: For AAAA (28) / HTTPS (65) on a Nivora domain, returning NOERROR with ANCOUNT=0 (NODATA)
    // per RFC 4074 prevents Windows/Chrome from seeing an upstream NXDOMAIN race!
    Some(resp)
}

fn parse_qname(pkt: &[u8], mut pos: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut total = 0usize;
    loop {
        let len = *pkt.get(pos)? as usize;
        pos += 1;
        if len == 0 {
            break;
        }
        // Reject pointers or oversized labels inside QNAME
        if (len & 0xC0) != 0 || len > 63 || pos + len > pkt.len() {
            return None;
        }
        total += len + 1;
        if total > 255 {
            return None;
        }
        let label = std::str::from_utf8(&pkt[pos..pos + len]).ok()?;
        labels.push(label.to_ascii_lowercase());
        pos += len;
    }
    if labels.is_empty() {
        return None;
    }
    Some((labels.join("."), pos))
}

fn pick_best_ip(client_ip: IpAddr, lan_ips: &[Ipv4Addr]) -> Ipv4Addr {
    if lan_ips.is_empty() {
        return Ipv4Addr::LOCALHOST;
    }
    if let IpAddr::V4(c4) = client_ip {
        if c4.is_loopback() {
            // Even when queried locally on the server via `nslookup www.mywebsite.test 127.0.0.1`,
            // returning the server's LAN IP works both locally and proves LAN resolution!
            return lan_ips[0];
        }
        let c_bits = u32::from(c4);
        if let Some(&best) = lan_ips
            .iter()
            .max_by_key(|&&ip| (u32::from(ip) ^ c_bits).leading_zeros())
        {
            return best;
        }
    }
    lan_ips[0]
}

fn forward_udp(pkt: &[u8], upstreams: &[SocketAddr]) -> Option<Vec<u8>> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    let _ = sock.set_read_timeout(Some(Duration::from_millis(1800)));
    let mut resp = [0u8; 2048];
    for up in upstreams {
        if sock.send_to(pkt, up).is_err() {
            continue;
        }
        if let Ok((n, _)) = sock.recv_from(&mut resp) {
            if n >= 12 && resp[0..2] == pkt[0..2] {
                return Some(resp[..n].to_vec());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Host;

    fn build_query(id: u16, domain: &str, qtype: u16) -> Vec<u8> {
        let mut q = Vec::new();
        q.extend_from_slice(&id.to_be_bytes());
        q.extend_from_slice(&0x0100u16.to_be_bytes()); // standard recursive query
        q.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1
        q.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        for lbl in domain.split('.') {
            q.push(lbl.len() as u8);
            q.extend_from_slice(lbl.as_bytes());
        }
        q.push(0);
        q.extend_from_slice(&qtype.to_be_bytes());
        q.extend_from_slice(&1u16.to_be_bytes()); // IN
        q
    }

    #[test]
    fn resolves_nivora_domains_and_hot_reloads() {
        let mut settings = Settings::default();
        settings.hosts.push(Host {
            name: "www.mywebsite.test".into(),
            enabled: true,
            ..Default::default()
        });
        let lan_ips = vec!["192.168.1.50".to_string()];
        let srv = DnsServer::start(18_853, &settings, &lan_ips).expect("start test DNS server");

        let cli = UdpSocket::bind("127.0.0.1:0").unwrap();
        cli.set_read_timeout(Some(Duration::from_secs(2))).unwrap();

        // 1. A query for `www.mywebsite.test` -> 192.168.1.50
        let q1 = build_query(0x1234, "www.mywebsite.test", 1);
        cli.send_to(&q1, "127.0.0.1:18853").unwrap();
        let mut buf = [0u8; 512];
        let (n, _) = cli.recv_from(&mut buf).unwrap();
        assert!(n >= 16);
        assert_eq!(&buf[0..2], &[0x12, 0x34]);
        assert_eq!(buf[3] & 0x0F, 0); // NOERROR
        assert_eq!(u16::from_be_bytes([buf[6], buf[7]]), 1); // ANCOUNT=1
        assert_eq!(&buf[n - 4..n], &[192, 168, 1, 50]);

        // 2. Bare companion `mywebsite.test` -> 192.168.1.50
        let q2 = build_query(0x2222, "mywebsite.test", 1);
        cli.send_to(&q2, "127.0.0.1:18853").unwrap();
        let (n2, _) = cli.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[n2 - 4..n2], &[192, 168, 1, 50]);

        // 3. AAAA query (28) -> NOERROR with ANCOUNT=0 (NODATA, prevents NXDOMAIN caching!)
        let q3 = build_query(0x3333, "www.mywebsite.test", 28);
        cli.send_to(&q3, "127.0.0.1:18853").unwrap();
        let (n3, _) = cli.recv_from(&mut buf).unwrap();
        assert!(n3 >= 12);
        assert_eq!(buf[3] & 0x0F, 0); // NOERROR
        assert_eq!(u16::from_be_bytes([buf[6], buf[7]]), 0); // ANCOUNT=0

        // 4. Hot-reload new domain `api.mywebsite.test` without restarting socket
        settings.hosts.push(Host {
            name: "api.mywebsite.test".into(),
            enabled: true,
            ..Default::default()
        });
        srv.update(&settings, &lan_ips);
        let q4 = build_query(0x4444, "api.mywebsite.test", 1);
        cli.send_to(&q4, "127.0.0.1:18853").unwrap();
        let (n4, _) = cli.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[n4 - 4..n4], &[192, 168, 1, 50]);

        srv.stop();
    }
}
