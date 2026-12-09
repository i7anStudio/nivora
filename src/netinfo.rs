//! Local network IPv4 detection and LAN sharing URLs (`sslip.io` / `nip.io`, direct IP, & dedicated LAN ports).

use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs, UdpSocket};

use crate::process::{hidden, run_capture};

/// All non-loopback, non-link-local IPv4 addresses on active network interfaces.
/// Combines outbound UDP routing, native Win32 Winsock `getaddrinfo(COMPUTERNAME)` (works 100%
/// offline and on any Windows display language), and `ipconfig` parsing.
pub fn all_lan_ips() -> Vec<String> {
    let mut out = Vec::new();
    let mut push_v4 = |v4: Ipv4Addr| {
        if !v4.is_loopback()
            && !v4.is_link_local()
            && !v4.is_unspecified()
            && !v4.is_broadcast()
            && !v4.is_multicast()
        {
            let s = v4.to_string();
            if !out.contains(&s) {
                out.push(s);
            }
        }
    };

    // 1. Primary outbound route (try public & common private gateways so isolated LANs work too).
    for target in ["8.8.8.8:80", "192.168.1.1:80", "192.168.0.1:80", "10.0.0.1:80", "172.16.0.1:80"] {
        if let Some(v4) = probe_route_ip(target) {
            push_v4(v4);
        }
    }

    // 2. Native Winsock hostname resolution (locale-independent, works completely offline).
    if let Ok(host) = std::env::var("COMPUTERNAME") {
        if !host.trim().is_empty() {
            if let Ok(addrs) = (host.as_str(), 0u16).to_socket_addrs() {
                for sa in addrs {
                    if let IpAddr::V4(v4) = sa.ip() {
                        push_v4(v4);
                    }
                }
            }
        }
    }

    // 3. Fallback `ipconfig` scan (handles any extra virtual/VLAN adapters).
    if let Ok((true, text)) = run_capture(&mut hidden("ipconfig")) {
        for line in text.lines() {
            let t = line.trim();
            if t.contains("IPv4") || t.contains("IP Address") {
                if let Some((_, right)) = t.split_once(':') {
                    // Strip any parenthetical suffix like `(Preferred)` in any language.
                    let token = right
                        .split(['(', ' '])
                        .map(str::trim)
                        .find(|s| !s.is_empty())
                        .unwrap_or("");
                    if let Ok(v4) = token.parse::<Ipv4Addr>() {
                        push_v4(v4);
                    }
                }
            }
        }
    }
    out
}

fn probe_route_ip(target: &str) -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect(target).ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_unspecified() => Some(v4),
        _ => None,
    }
}

fn sanitize_label(label: &str) -> String {
    let clean: String = label
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    clean.trim_matches('-').to_lowercase()
}

/// Drops ONLY the final TLD label (`myproject.test` -> `myproject`, `www.mywebsite.test` -> `www.mywebsite`),
/// preserving multi-label prefixes like `www.mywebsite` so multiple `www.*.test` hosts never collide!
pub fn domain_without_tld(host_name: &str) -> String {
    let lower = host_name.trim().trim_matches('.').to_lowercase();
    if lower.is_empty() || lower == "localhost" {
        return "localhost".into();
    }
    let parts: Vec<&str> = lower.split('.').filter(|p| !p.is_empty()).collect();
    let keep = if parts.len() >= 2 {
        &parts[..parts.len() - 1]
    } else {
        &parts[..]
    };
    let labels: Vec<String> = keep
        .iter()
        .map(|p| sanitize_label(p))
        .filter(|p| !p.is_empty())
        .collect();
    if labels.is_empty() {
        "site".into()
    } else {
        labels.join(".")
    }
}

/// Converts any custom domain to `.localhost` while preserving subdomains
/// (`www.mywebsite.test` -> `www.mywebsite.localhost`, `myproject.test` -> `myproject.localhost`).
pub fn to_localhost_domain(host_name: &str) -> String {
    let base = domain_without_tld(host_name);
    if base == "localhost" {
        "localhost".into()
    } else {
        format!("{base}.localhost")
    }
}

/// Converts any domain or project name into a single-label RFC 6762 mDNS `.local` domain
/// (`www.mywebsite.test` -> `mywebsite.local`, `mywebsite.dev` -> `mywebsite.local`,
/// `hr.mywebsite.test` -> `hr-mywebsite.local`) that Windows 10/11, macOS, iOS, and Android resolve
/// automatically over LAN multicast (`224.0.0.251:5353`) with zero client or router setup!
pub fn to_mdns_local_domain(host_name: &str) -> String {
    let lower = host_name.trim().trim_matches('.').to_lowercase();
    if lower.is_empty() || lower == "localhost" {
        return "nivora.local".into();
    }
    let no_www = lower.strip_prefix("www.").unwrap_or(&lower);
    let parts: Vec<&str> = no_www.split('.').filter(|p| !p.is_empty()).collect();
    let keep = if parts.len() >= 2 {
        &parts[..parts.len() - 1]
    } else {
        &parts[..]
    };
    let joined: Vec<String> = keep
        .iter()
        .map(|p| sanitize_label(p))
        .filter(|p| !p.is_empty())
        .collect();
    let single = if joined.is_empty() {
        "site".to_string()
    } else {
        joined.join("-")
    };
    let truncated: String = single.chars().take(60).collect();
    format!("{}.local", truncated.trim_matches('-'))
}

/// Automatic `.local` mDNS alias for any non-`localhost` host.
pub fn host_mdns_alias(host_name: &str) -> Option<String> {
    if host_name.trim().eq_ignore_ascii_case("localhost") {
        None
    } else {
        Some(to_mdns_local_domain(host_name))
    }
}

/// Returns `true` when `domain` is a 2-label RFC 6762 mDNS name like `mywebsite.local`
/// (no `www.` subdomain), which Windows 10/11, macOS, iOS, and Android resolve natively over mDNS.
pub fn is_single_label_local(domain: &str) -> bool {
    let clean = domain.trim().trim_matches('.').to_ascii_lowercase();
    if let Some(stem) = clean.strip_suffix(".local") {
        !stem.is_empty() && !stem.contains('.')
    } else {
        false
    }
}

/// Ready-to-share `.local` mDNS URL (`https://mywebsite.local/` or `http://mywebsite.local/`)
/// that works across the organization's LAN without buying a domain, without tokens, and without IPs.
pub fn lan_local_url(
    host_name: &str,
    https: bool,
    http_port: u16,
    https_port: u16,
    path_suffix: &str,
) -> String {
    let domain = to_mdns_local_domain(host_name);
    format_url(&domain, https, http_port, https_port, path_suffix)
}

/// Companion `www.` or bare domain (`www.mywebsite.test` <-> `mywebsite.test`), so users who configure
/// `www.mywebsite.test` can also type `mywebsite.test` (and vice versa) when unclaimed by another host.
pub fn companion_domain(host_name: &str) -> Option<String> {
    let lower = host_name.trim().trim_matches('.').to_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") {
        return None;
    }
    if let Some(stripped) = lower.strip_prefix("www.") {
        if stripped.contains('.') {
            return Some(stripped.to_string());
        }
    } else if lower.contains('.') {
        return Some(format!("www.{lower}"));
    }
    None
}

/// Wildcard DNS aliases (`sslip.io` and `nip.io`) that resolve directly to `lan_ip`.
/// For `www.mywebsite.test` on `192.168.1.50`, generates:
/// * `www.mywebsite.192.168.1.50.sslip.io` (preserves full `www.mywebsite` prefix!)
/// * `www-mywebsite.192.168.1.50.sslip.io` (single-label dashed form)
/// * `mywebsite.192.168.1.50.sslip.io` (short bare form without `www.`)
/// plus `.nip.io` equivalents.
pub fn lan_wildcard_aliases(host_name: &str, lan_ips: &[String]) -> Vec<String> {
    if host_name.eq_ignore_ascii_case("localhost") {
        return Vec::new();
    }
    let dotted = domain_without_tld(host_name);
    let dashed = dotted.replace('.', "-");
    let bare = dotted.strip_prefix("www.").unwrap_or(&dotted).to_string();

    let mut prefixes = vec![dotted];
    if !prefixes.contains(&dashed) {
        prefixes.push(dashed);
    }
    if !bare.is_empty() && !prefixes.contains(&bare) {
        prefixes.push(bare);
    }

    let mut out = Vec::new();
    for ip in lan_ips {
        for p in &prefixes {
            let s1 = format!("{p}.{ip}.sslip.io");
            if !out.contains(&s1) {
                out.push(s1);
            }
            let s2 = format!("{p}.{ip}.nip.io");
            if !out.contains(&s2) {
                out.push(s2);
            }
        }
    }
    out
}

/// Direct IP URL (`https://192.168.1.50/` or `https://192.168.1.50:8441/`).
pub fn lan_ip_url(
    lan_ip: &str,
    https: bool,
    http_port: u16,
    https_port: u16,
    path_suffix: &str,
) -> String {
    format_url(lan_ip, https, http_port, https_port, path_suffix)
}

/// Direct IP URL on a host's dedicated `lan_port` (`https://192.168.1.50:8441/`),
/// allowing every site on the server to be accessed directly by IP even on offline LANs!
pub fn lan_dedicated_port_url(lan_ip: &str, https: bool, lan_port: u16, path_suffix: &str) -> String {
    format_url(lan_ip, https, lan_port, lan_port, path_suffix)
}

fn format_url(domain: &str, https: bool, http_port: u16, https_port: u16, path_suffix: &str) -> String {
    let suffix = if path_suffix.is_empty() || path_suffix == "/" {
        "/"
    } else {
        path_suffix
    };
    if https {
        if https_port == 443 {
            format!("https://{domain}{suffix}")
        } else {
            format!("https://{domain}:{https_port}{suffix}")
        }
    } else if http_port == 80 {
        format!("http://{domain}{suffix}")
    } else {
        format!("http://{domain}:{http_port}{suffix}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn www_domains_do_not_collide() {
        assert_eq!(domain_without_tld("www.mywebsite.test"), "www.mywebsite");
        assert_eq!(domain_without_tld("www.shop.test"), "www.shop");
        assert_eq!(domain_without_tld("myproject.test"), "myproject");
        assert_eq!(to_localhost_domain("www.mywebsite.test"), "www.mywebsite.localhost");
        assert_eq!(
            to_mdns_local_domain("www.mywebsite.test"),
            "mywebsite.local"
        );
        assert_eq!(
            to_mdns_local_domain("www.mywebsite.dev"),
            "mywebsite.local"
        );
        assert_eq!(
            to_mdns_local_domain("mywebsite.local"),
            "mywebsite.local"
        );
        assert_eq!(companion_domain("www.mywebsite.test").as_deref(), Some("mywebsite.test"));
        assert_eq!(companion_domain("mywebsite.test").as_deref(), Some("www.mywebsite.test"));

        let a1 = lan_wildcard_aliases("www.mywebsite.test", &["192.168.1.50".into()]);
        let a2 = lan_wildcard_aliases("www.shop.test", &["192.168.1.50".into()]);
        assert!(a1.contains(&"www.mywebsite.192.168.1.50.sslip.io".to_string()));
        assert!(a1.contains(&"mywebsite.192.168.1.50.sslip.io".to_string()));
        assert!(a2.contains(&"www.shop.192.168.1.50.sslip.io".to_string()));
        assert!(!a1.iter().any(|x| a2.contains(x)));
    }
}
