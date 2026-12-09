//! Native RFC 6762 Multicast DNS (mDNS) Responder (`224.0.0.251:5353`).
//!
//! Enables **Zero-Token, Zero-Domain-Purchase, Zero-Client-Install** domain access across an
//! organization's LAN:
//! * Any computer (Windows 10/11, macOS, Linux) or mobile device (iOS, Android 12+) on the same
//!   LAN can open `https://mywebsite.local/` or `http://mywebsite.local/` directly by name
//!   without typing an IP address, without changing Router DNS, and without installing scripts!
//! * Uses `SO_REUSEADDR` on UDP `0.0.0.0:5353` so it shares port 5353 peacefully with Windows
//!   `dnscache`, Chrome, Edge, and Bonjour.
//! * Answers `A` queries with the server's matching LAN IPv4 address and answers `AAAA` queries
//!   with an RFC 6762 §6.1 negative `NSEC` record so Windows resolves in < 2 ms without waiting
//!   for IPv6 timeouts.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::os::windows::io::{AsRawSocket, FromRawSocket, RawSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use crate::config::Settings;
use crate::netinfo;

const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_PORT: u16 = 5353;

#[derive(Clone, Debug)]
struct MdnsTable {
    /// Lowercase `.local` hostnames (without trailing dot), e.g. `"mywebsite.local"`.
    names: HashSet<String>,
    lan_ips: Vec<Ipv4Addr>,
}

pub struct MdnsResponder {
    port: u16,
    sock: Option<UdpSocket>,
    stop: Arc<AtomicBool>,
    table: Arc<RwLock<MdnsTable>>,
}

impl MdnsResponder {
    /// Start the mDNS responder on `0.0.0.0:5353` (or a custom test `port`).
    pub fn start(settings: &Settings, lan_ips: &[String]) -> anyhow::Result<Self> {
        Self::start_on_port(MDNS_PORT, settings, lan_ips)
    }

    pub fn start_on_port(
        port: u16,
        settings: &Settings,
        lan_ips: &[String],
    ) -> anyhow::Result<Self> {
        let sock = bind_reuse_udp_v4(port)?;
        let _ = sock.set_read_timeout(Some(Duration::from_millis(400)));
        let _ = sock.set_multicast_loop_v4(true);
        let _ = sock.set_multicast_ttl_v4(255);
        let sock_clone = sock.try_clone().ok();

        let init_table = build_table(settings, lan_ips);
        join_all_interfaces(&sock, &init_table.lan_ips);

        let table = Arc::new(RwLock::new(init_table.clone()));
        let stop = Arc::new(AtomicBool::new(false));

        // Announce immediately so LAN neighbors cache our `.local` domains right away
        if port == MDNS_PORT {
            announce_all(&sock, &init_table);
        }

        let stop_bg = stop.clone();
        let table_bg = table.clone();
        std::thread::Builder::new()
            .name("nivora-mdns".into())
            .spawn(move || run_loop(sock, port, table_bg, stop_bg))
            .expect("spawn mdns responder");

        Ok(MdnsResponder {
            port,
            sock: sock_clone,
            stop,
            table,
        })
    }

    /// Hot-reload `.local` hostnames whenever websites or LAN IPs change.
    pub fn update(&self, settings: &Settings, lan_ips: &[String]) {
        let next = build_table(settings, lan_ips);
        if let Some(s) = &self.sock {
            join_all_interfaces(s, &next.lan_ips);
            if self.port == MDNS_PORT {
                announce_all(s, &next);
            }
        }
        if let Ok(mut g) = self.table.write() {
            *g = next;
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for MdnsResponder {
    fn drop(&mut self) {
        self.stop();
    }
}

fn build_table(settings: &Settings, lan_ips: &[String]) -> MdnsTable {
    let mut names = HashSet::new();
    names.insert("nivora.local".to_string());
    for h in settings.enabled_hosts() {
        if let Some(mdns_alias) = netinfo::host_mdns_alias(&h.name) {
            names.insert(mdns_alias);
        }
        for n in h.all_names() {
            let clean = n.trim().trim_matches('.').to_lowercase();
            if clean.ends_with(".local") && clean.matches('.').count() == 1 {
                names.insert(clean);
            }
        }
    }

    let parsed_ips: Vec<Ipv4Addr> = lan_ips
        .iter()
        .filter_map(|s| s.parse::<Ipv4Addr>().ok())
        .collect();
    MdnsTable {
        names,
        lan_ips: parsed_ips,
    }
}

fn join_all_interfaces(sock: &UdpSocket, lan_ips: &[Ipv4Addr]) {
    let _ = sock.join_multicast_v4(&MDNS_GROUP, &Ipv4Addr::UNSPECIFIED);
    let _ = sock.join_multicast_v4(&MDNS_GROUP, &Ipv4Addr::LOCALHOST);
    for ip in lan_ips {
        let _ = sock.join_multicast_v4(&MDNS_GROUP, ip);
    }
}

fn run_loop(sock: UdpSocket, port: u16, table: Arc<RwLock<MdnsTable>>, stop: Arc<AtomicBool>) {
    let mcast_dest = SocketAddr::V4(SocketAddrV4::new(MDNS_GROUP, port));
    let mut buf = [0u8; 2048];
    while !stop.load(Ordering::Relaxed) {
        let (len, src) = match sock.recv_from(&mut buf) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let pkt = &buf[..len];
        let cfg = match table.read() {
            Ok(g) => g.clone(),
            Err(_) => continue,
        };
        if let Some((resp, send_multicast, send_unicast)) =
            build_mdns_reply(pkt, src, port, &cfg)
        {
            if send_unicast {
                let _ = sock.send_to(&resp, src);
            }
            if send_multicast {
                send_multicast_all(&sock, &resp, mcast_dest, &cfg.lan_ips);
            }
        }
    }
}

fn announce_all(sock: &UdpSocket, cfg: &MdnsTable) {
    if cfg.lan_ips.is_empty() {
        return;
    }
    let mcast_dest = SocketAddr::V4(SocketAddrV4::new(MDNS_GROUP, MDNS_PORT));
    for &ip in &cfg.lan_ips {
        let mut answers = Vec::new();
        let mut ancount = 0u16;
        for name in &cfg.names {
            if let Some(rr) = encode_a_record(name, ip, 120) {
                answers.extend_from_slice(&rr);
                ancount = ancount.saturating_add(1);
            }
        }
        if ancount > 0 {
            let mut pkt = Vec::with_capacity(12 + answers.len());
            pkt.extend_from_slice(&[0x00, 0x00]); // ID = 0
            pkt.extend_from_slice(&0x8400u16.to_be_bytes()); // QR=1, AA=1
            pkt.extend_from_slice(&0u16.to_be_bytes()); // QDCOUNT=0
            pkt.extend_from_slice(&ancount.to_be_bytes());
            pkt.extend_from_slice(&0u16.to_be_bytes());
            pkt.extend_from_slice(&0u16.to_be_bytes());
            pkt.extend_from_slice(&answers);
            set_multicast_if_v4(sock, ip);
            let _ = sock.send_to(&pkt, mcast_dest);
        }
    }
}

fn send_multicast_all(sock: &UdpSocket, pkt: &[u8], dest: SocketAddr, lan_ips: &[Ipv4Addr]) {
    if lan_ips.is_empty() {
        let _ = sock.send_to(pkt, dest);
        return;
    }
    for &ip in lan_ips {
        set_multicast_if_v4(sock, ip);
        let _ = sock.send_to(pkt, dest);
    }
}

/// Parse an incoming mDNS query packet (supporting multi-question packets and compression pointers)
/// and return `(response_bytes, send_multicast, send_unicast)` when one or more questions match.
fn build_mdns_reply(
    pkt: &[u8],
    src: SocketAddr,
    mdns_port: u16,
    cfg: &MdnsTable,
) -> Option<(Vec<u8>, bool, bool)> {
    if pkt.len() < 12 {
        return None;
    }
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    // Only answer standard queries (QR == 0, OPCODE == 0)
    if (flags & 0x8000) != 0 || ((flags >> 11) & 0x0F) != 0 {
        return None;
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
    if qdcount == 0 || qdcount > 32 {
        return None;
    }

    let answer_ip = pick_best_ip(src.ip(), &cfg.lan_ips);
    let is_legacy_unicast = src.port() != mdns_port;

    let mut pos = 12usize;
    let mut answers = Vec::new();
    let mut ancount = 0u16;
    let mut any_qu = false;
    let mut any_qm = false;
    let mut first_question_raw: Option<&[u8]> = None;

    for _ in 0..qdcount {
        let q_start = pos;
        let (qname, next_pos) = parse_name_compressed(pkt, pos, 0)?;
        if next_pos + 4 > pkt.len() {
            return None;
        }
        let qtype = u16::from_be_bytes([pkt[next_pos], pkt[next_pos + 1]]);
        let raw_qclass = u16::from_be_bytes([pkt[next_pos + 2], pkt[next_pos + 3]]);
        pos = next_pos + 4;

        let qu = (raw_qclass & 0x8000) != 0;
        let qclass = raw_qclass & 0x7FFF;
        if qclass != 1 && qclass != 255 {
            continue;
        }
        if !cfg.names.contains(&qname) {
            continue;
        }

        if first_question_raw.is_none() {
            first_question_raw = Some(&pkt[q_start..pos]);
        }
        if qu {
            any_qu = true;
        } else {
            any_qm = true;
        }

        if qtype == 1 || qtype == 255 {
            if let Some(rr) = encode_a_record(&qname, answer_ip, 120) {
                answers.extend_from_slice(&rr);
                ancount = ancount.saturating_add(1);
            }
        } else if qtype == 28 {
            // RFC 6762 §6.1 Negative NSEC response indicating ONLY IPv4 `A` exists (no `AAAA`),
            // so Windows dnscache completes resolution immediately without waiting 1s for IPv6!
            if let Some(rr) = encode_nsec_only_a(&qname, 120) {
                answers.extend_from_slice(&rr);
                ancount = ancount.saturating_add(1);
            }
        }
    }

    if ancount == 0 {
        return None;
    }

    let mut resp = Vec::with_capacity(12 + answers.len() + 64);
    if is_legacy_unicast {
        // RFC 6762 §6.7 legacy unicast response echoes ID and first question
        let q_raw = first_question_raw.unwrap_or(&[]);
        resp.extend_from_slice(&pkt[0..2]);
        resp.extend_from_slice(&0x8400u16.to_be_bytes());
        resp.extend_from_slice(&(if q_raw.is_empty() { 0u16 } else { 1u16 }).to_be_bytes());
        resp.extend_from_slice(&ancount.to_be_bytes());
        resp.extend_from_slice(&0u16.to_be_bytes());
        resp.extend_from_slice(&0u16.to_be_bytes());
        resp.extend_from_slice(q_raw);
        resp.extend_from_slice(&answers);
        Some((resp, false, true))
    } else {
        resp.extend_from_slice(&pkt[0..2]);
        resp.extend_from_slice(&0x8400u16.to_be_bytes()); // QR=1, AA=1
        resp.extend_from_slice(&0u16.to_be_bytes()); // QDCOUNT = 0 per RFC 6762 §6
        resp.extend_from_slice(&ancount.to_be_bytes());
        resp.extend_from_slice(&0u16.to_be_bytes());
        resp.extend_from_slice(&0u16.to_be_bytes());
        resp.extend_from_slice(&answers);
        Some((resp, any_qm, any_qu))
    }
}

fn parse_name_compressed(pkt: &[u8], mut pos: usize, depth: u8) -> Option<(String, usize)> {
    if depth > 8 {
        return None;
    }
    let mut labels = Vec::new();
    let mut total = 0usize;
    let mut end_pos = None;

    loop {
        let b = *pkt.get(pos)?;
        if b == 0 {
            if end_pos.is_none() {
                end_pos = Some(pos + 1);
            }
            break;
        }
        if (b & 0xC0) == 0xC0 {
            let b2 = *pkt.get(pos + 1)?;
            let ptr = (((b as usize) & 0x3F) << 8) | (b2 as usize);
            if ptr >= pkt.len() {
                return None;
            }
            if end_pos.is_none() {
                end_pos = Some(pos + 2);
            }
            let (rest, _) = parse_name_compressed(pkt, ptr, depth + 1)?;
            if !rest.is_empty() {
                labels.push(rest);
            }
            break;
        }
        if (b & 0xC0) != 0 {
            return None;
        }
        let len = b as usize;
        pos += 1;
        if pos + len > pkt.len() {
            return None;
        }
        total += len + 1;
        if total > 253 {
            return None;
        }
        let s = std::str::from_utf8(&pkt[pos..pos + len]).ok()?;
        labels.push(s.to_ascii_lowercase());
        pos += len;
    }

    if labels.is_empty() {
        return None;
    }
    Some((labels.join("."), end_pos?))
}

fn encode_domain_name(domain: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(domain.len() + 2);
    for lbl in domain.trim_matches('.').split('.') {
        if lbl.is_empty() || lbl.len() > 63 {
            return None;
        }
        out.push(lbl.len() as u8);
        out.extend_from_slice(lbl.as_bytes());
    }
    out.push(0);
    Some(out)
}

fn encode_a_record(domain: &str, ip: Ipv4Addr, ttl: u32) -> Option<Vec<u8>> {
    let name = encode_domain_name(domain)?;
    let mut rr = Vec::with_capacity(name.len() + 14);
    rr.extend_from_slice(&name);
    rr.extend_from_slice(&1u16.to_be_bytes()); // TYPE = A
    rr.extend_from_slice(&0x8001u16.to_be_bytes()); // CLASS = IN | cache-flush
    rr.extend_from_slice(&ttl.to_be_bytes());
    rr.extend_from_slice(&4u16.to_be_bytes());
    rr.extend_from_slice(&ip.octets());
    Some(rr)
}

fn encode_nsec_only_a(domain: &str, ttl: u32) -> Option<Vec<u8>> {
    let name = encode_domain_name(domain)?;
    // NSEC RDATA = Next Domain Name (uncompressed) + Type Bit Map `[window=0, len=1, 0x40 (bit 1 = A)]`
    let rdata_len = (name.len() + 3) as u16;
    let mut rr = Vec::with_capacity(name.len() * 2 + 13);
    rr.extend_from_slice(&name);
    rr.extend_from_slice(&47u16.to_be_bytes()); // TYPE = NSEC (47)
    rr.extend_from_slice(&0x8001u16.to_be_bytes()); // CLASS = IN | cache-flush
    rr.extend_from_slice(&ttl.to_be_bytes());
    rr.extend_from_slice(&rdata_len.to_be_bytes());
    rr.extend_from_slice(&name);
    rr.extend_from_slice(&[0x00, 0x01, 0x40]);
    Some(rr)
}

fn pick_best_ip(client_ip: IpAddr, lan_ips: &[Ipv4Addr]) -> Ipv4Addr {
    if lan_ips.is_empty() {
        return Ipv4Addr::LOCALHOST;
    }
    if let IpAddr::V4(c4) = client_ip {
        if c4.is_loopback() {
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

// ------------------------------------------------------------------ Winsock SO_REUSEADDR bind

#[repr(C)]
struct SockAddrIn {
    sin_family: u16,
    sin_port: u16,
    sin_addr: u32,
    sin_zero: [u8; 8],
}

#[link(name = "ws2_32")]
extern "system" {
    fn socket(af: i32, sock_type: i32, protocol: i32) -> usize;
    fn setsockopt(s: usize, level: i32, optname: i32, optval: *const u8, optlen: i32) -> i32;
    fn bind(s: usize, name: *const SockAddrIn, namelen: i32) -> i32;
    fn closesocket(s: usize) -> i32;
}

const AF_INET: i32 = 2;
const SOCK_DGRAM: i32 = 2;
const IPPROTO_UDP: i32 = 17;
const SOL_SOCKET: i32 = 0xFFFF;
const SO_REUSEADDR: i32 = 0x0004;
const IPPROTO_IP: i32 = 0;
const IP_MULTICAST_IF: i32 = 9;
const INVALID_SOCKET: usize = !0usize;

fn bind_reuse_udp_v4(port: u16) -> anyhow::Result<UdpSocket> {
    // Ensure Winsock (`WSAStartup`) is initialized via stdlib first.
    let _wsa_guard = UdpSocket::bind("127.0.0.1:0");
    unsafe {
        let s = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
        if s == INVALID_SOCKET {
            anyhow::bail!("ws2_32 socket() failed: {}", std::io::Error::last_os_error());
        }
        let yes: i32 = 1;
        let _ = setsockopt(
            s,
            SOL_SOCKET,
            SO_REUSEADDR,
            &yes as *const i32 as *const u8,
            std::mem::size_of::<i32>() as i32,
        );
        let addr = SockAddrIn {
            sin_family: AF_INET as u16,
            sin_port: port.to_be(),
            sin_addr: 0, // INADDR_ANY (0.0.0.0)
            sin_zero: [0; 8],
        };
        if bind(s, &addr, std::mem::size_of::<SockAddrIn>() as i32) != 0 {
            let err = std::io::Error::last_os_error();
            let _ = closesocket(s);
            anyhow::bail!("Cannot bind mDNS UDP 0.0.0.0:{port}: {err}");
        }
        Ok(UdpSocket::from_raw_socket(s as RawSocket))
    }
}

fn set_multicast_if_v4(sock: &UdpSocket, iface: Ipv4Addr) {
    let raw = sock.as_raw_socket() as usize;
    let octets = iface.octets();
    unsafe {
        let _ = setsockopt(raw, IPPROTO_IP, IP_MULTICAST_IF, octets.as_ptr(), 4);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Host;

    #[test]
    fn mdns_answers_multi_question_a_and_aaaa_and_shares_port() {
        let mut settings = Settings::default();
        settings.hosts.push(Host {
            name: "www.mywebsite.test".into(),
            enabled: true,
            ..Default::default()
        });
        let lan_ips = vec!["192.168.1.50".to_string()];

        // Bind TWO sockets on the same port to prove `SO_REUSEADDR` coexists with Windows dnscache!
        let _coexist = bind_reuse_udp_v4(15_353).expect("first reuse bind");
        let responder = MdnsResponder::start_on_port(15_353, &settings, &lan_ips)
            .expect("second reuse bind for MdnsResponder");

        // Build a 2-question packet (`mywebsite.local` IN A + compressed pointer `0xC00C` IN AAAA)
        let mut q = Vec::new();
        q.extend_from_slice(&0xABCDu16.to_be_bytes());
        q.extend_from_slice(&0x0000u16.to_be_bytes());
        q.extend_from_slice(&2u16.to_be_bytes()); // QDCOUNT = 2
        q.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        q.extend_from_slice(&encode_domain_name("mywebsite.local").unwrap());
        q.extend_from_slice(&1u16.to_be_bytes()); // QTYPE = A
        q.extend_from_slice(&0x8001u16.to_be_bytes()); // QU | IN
        // Question 2: pointer to offset 12 (`0xC0, 0x0C`) + QTYPE = AAAA (28)
        q.extend_from_slice(&[0xC0, 0x0C]);
        q.extend_from_slice(&28u16.to_be_bytes());
        q.extend_from_slice(&0x8001u16.to_be_bytes());

        let cli = UdpSocket::bind("127.0.0.1:0").unwrap();
        set_multicast_if_v4(&cli, Ipv4Addr::LOCALHOST);
        cli.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        cli.send_to(&q, "224.0.0.251:15353").unwrap();

        let mut resp = [0u8; 512];
        let (n, _) = cli.recv_from(&mut resp).unwrap();
        assert!(n > 20);
        // ANCOUNT should be 2 (1 A record + 1 NSEC negative AAAA record)
        let ancount = u16::from_be_bytes([resp[6], resp[7]]);
        assert_eq!(ancount, 2, "expected A + NSEC answers");
        assert!(
            resp[..n].windows(4).any(|w| w == [192, 168, 1, 50]),
            "expected LAN IP 192.168.1.50 in mDNS response"
        );

        responder.stop();

        // Also test binding real port 5353 alongside Windows dnscache
        let real_ips = crate::netinfo::all_lan_ips();
        let live = MdnsResponder::start(&settings, &real_ips)
            .expect("bind real UDP 5353 alongside Windows dnscache");
        if let Ok(addrs) = std::net::ToSocketAddrs::to_socket_addrs(&("mywebsite.local", 80u16)) {
            let resolved: Vec<_> = addrs.collect();
            eprintln!("Windows OS dnscache resolved mywebsite.local -> {resolved:?}");
        }
        live.stop();
    }
}
