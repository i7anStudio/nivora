//! Management of the Windows `hosts` file for custom local domains (e.g. `myshop.test`).
//!
//! * Domains ending in `.localhost` (e.g. `myshop.localhost`) resolve to `127.0.0.1`
//!   automatically in modern browsers (RFC 6761) without touching the `hosts` file.
//! * For other custom TLDs (e.g. `.test`), Nivora updates its marked block in `hosts`
//!   when run as Administrator, without performing self-elevation tricks that trigger
//!   endpoint antivirus false positives.

use std::path::{Path, PathBuf};

use crate::config::Settings;
use crate::process::{hidden, run_capture};

const BEGIN: &str = "# >>> Nivora managed hosts (do not edit inside this block) >>>";
const END: &str = "# <<< Nivora managed hosts <<<";

#[derive(Debug, PartialEq)]
pub enum SyncResult {
    Unchanged,
    Updated,
}

pub fn hosts_path() -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join("drivers").join("etc").join("hosts")
}

/// Names that should be written to 127.0.0.1 when syncing `hosts` (including automatic
/// `www.` / bare companions like `www.mywebsite.test` <-> `mywebsite.test`).
pub fn wanted_names(settings: &Settings) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for h in settings.enabled_hosts() {
        for n in settings.effective_host_names(h) {
            let n = n.to_lowercase();
            if n == "localhost"
                || n.ends_with(".localhost")
                || n.parse::<std::net::IpAddr>().is_ok()
                || out.contains(&n)
            {
                continue;
            }
            out.push(n);
        }
    }
    out
}

/// Returns enabled explicit host names (such as `www.mywebsite.test`) that are NOT currently
/// present in `C:\Windows\System32\drivers\etc\hosts` (which causes `DNS_PROBE_FINISHED_NXDOMAIN`).
pub fn missing_names(settings: &Settings) -> Vec<String> {
    let mut explicit: Vec<String> = Vec::new();
    for h in settings.enabled_hosts() {
        for n in h.all_names() {
            let n = n.to_lowercase();
            if n == "localhost"
                || n.ends_with(".localhost")
                || (settings.listen_lan && crate::netinfo::is_single_label_local(&n))
                || n.parse::<std::net::IpAddr>().is_ok()
                || explicit.contains(&n)
            {
                continue;
            }
            explicit.push(n);
        }
    }
    if explicit.is_empty() {
        return Vec::new();
    }
    let current = read_hosts();
    let mut present = std::collections::HashSet::new();
    for line in current.lines() {
        let code = line.split('#').next().unwrap_or("").trim();
        if code.is_empty() {
            continue;
        }
        let mut parts = code.split_whitespace();
        let Some(ip) = parts.next() else { continue };
        if ip == "127.0.0.1" || ip == "::1" || ip == "0.0.0.0" {
            for host in parts {
                present.insert(host.to_lowercase());
            }
        }
    }
    explicit
        .into_iter()
        .filter(|n| !present.contains(&n.to_lowercase()))
        .collect()
}

pub fn render_block(names: &[String]) -> String {
    if names.is_empty() {
        return String::new();
    }
    let mut s = String::new();
    s.push_str(BEGIN);
    s.push_str("\r\n");
    for n in names {
        s.push_str(&format!("127.0.0.1\t{n}\r\n"));
    }
    s.push_str(END);
    s.push_str("\r\n");
    s
}

/// Replace (or remove) the Nivora block inside the hosts file text.
pub fn merge(current: &str, block: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in current.lines() {
        let t = line.trim();
        if t == BEGIN {
            inside = true;
            continue;
        }
        if t == END {
            inside = false;
            continue;
        }
        if !inside {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    while out.ends_with("\r\n\r\n") {
        out.truncate(out.len() - 2);
    }
    if !block.is_empty() {
        if !out.is_empty() && !out.ends_with("\r\n") {
            out.push_str("\r\n");
        }
        out.push_str("\r\n");
        out.push_str(block);
    }
    out
}

fn read_hosts() -> String {
    std::fs::read(hosts_path())
        .map(|b| String::from_utf8_lossy(&b).to_string())
        .unwrap_or_default()
}

fn write_hosts(content: &str) -> std::io::Result<()> {
    let p = hosts_path();
    if let Ok(meta) = std::fs::metadata(&p) {
        let mut perm = meta.permissions();
        if perm.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = std::fs::set_permissions(&p, perm);
        }
    }
    std::fs::write(&p, content)
}

fn flush_dns() {
    let _ = run_capture(&mut hidden("ipconfig").arg("/flushdns"));
}

/// Make the hosts file match settings if writable.
pub fn sync(settings: &Settings) -> anyhow::Result<SyncResult> {
    let block = render_block(&wanted_names(settings));
    let current = read_hosts();
    let new = merge(&current, &block);
    if new == current {
        return Ok(SyncResult::Unchanged);
    }
    match write_hosts(&new) {
        Ok(_) => {
            flush_dns();
            Ok(SyncResult::Updated)
        }
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            anyhow::bail!(
                "Cannot write Windows hosts file without Administrator rights. Either right-click Nivora -> 'Run as administrator' once to register .test domains, or use '*.localhost' domains (e.g. myshop.localhost) which work automatically without Administrator rights."
            )
        }
        Err(e) => Err(e.into()),
    }
}

/// Entry point kept for CLI compatibility (`nivora.exe --apply-hosts <file>`).
pub fn apply_block_file(path: &Path) -> i32 {
    let block = match std::fs::read_to_string(path) {
        Ok(b) => b,
        Err(_) => return 2,
    };
    let new = merge(&read_hosts(), &block);
    match write_hosts(&new) {
        Ok(_) => {
            flush_dns();
            0
        }
        Err(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merge_roundtrip() {
        let base = "# comment\r\n127.0.0.1 foo\r\n";
        let block = render_block(&["a.test".into(), "b.test".into()]);
        let merged = merge(base, &block);
        assert!(merged.contains("127.0.0.1\ta.test"));
        assert!(merged.starts_with("# comment\r\n127.0.0.1 foo\r\n"));
        assert_eq!(merge(&merged, &block), merged);
        assert_eq!(merge(&merged, ""), base);
    }
}
