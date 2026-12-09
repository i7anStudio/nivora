//! Zero-Client-Install HTTPS Public & LAN Tunnels powered by Cloudflare Tunnel (`cloudflared`).
//!
//! Creates a 100% browser-trusted `https://*.trycloudflare.com` link (or runs a Named Tunnel
//! token on the user's own permanent domain like `https://www.mywebsite.com`) so ANY device
//! inside or outside the LAN can open the website just like a normal public website — with
//! ZERO software, script, or certificate installation on client devices!

use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};

use anyhow::Context;

use crate::config::Host;
use crate::paths;
use crate::process::{hidden, run_capture};

const CLOUDFLARED_URL: &str =
    "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe";

/// Locate an existing `cloudflared.exe` binary.
pub fn find_exe() -> Option<PathBuf> {
    let candidates = [
        paths::user_stacks_dir().join("cloudflared").join("cloudflared.exe"),
        paths::exe_dir().join("stacks").join("cloudflared").join("cloudflared.exe"),
        paths::exe_dir().join("cloudflared.exe"),
    ];
    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }
    if let Ok((true, out)) = run_capture(&mut hidden("where.exe").arg("cloudflared.exe")) {
        for line in out.lines() {
            let p = PathBuf::from(line.trim());
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Download official `cloudflared.exe` from Cloudflare's GitHub Releases into Nivora's stacks folder.
pub fn download() -> anyhow::Result<PathBuf> {
    let dest_dir = paths::user_stacks_dir().join("cloudflared");
    std::fs::create_dir_all(&dest_dir)?;
    let dest = dest_dir.join("cloudflared.exe");
    let tmp = dest_dir.join("cloudflared.exe.part");
    let _ = std::fs::remove_file(&tmp);

    let sys_curl = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join("curl.exe");
    let curl_bin = if sys_curl.is_file() {
        sys_curl
    } else {
        PathBuf::from("curl.exe")
    };

    let (ok, out) = run_capture(
        hidden(curl_bin)
            .args(["-fL", "--retry", "2", "-o"])
            .arg(&tmp)
            .arg(CLOUDFLARED_URL),
    )
    .context("running curl.exe to download cloudflared")?;

    if !ok || !tmp.is_file() {
        let _ = std::fs::remove_file(&tmp);
        anyhow::bail!("Failed to download cloudflared.exe:\n{}", out.trim());
    }
    let len = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
    if len < 1_000_000 {
        let _ = std::fs::remove_file(&tmp);
        anyhow::bail!("Downloaded cloudflared.exe looks incomplete ({len} bytes).");
    }
    let _ = std::fs::remove_file(&dest);
    std::fs::rename(&tmp, &dest)?;
    Ok(dest)
}

pub fn log_path(host_name: &str) -> PathBuf {
    let safe: String = host_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    paths::logs_dir().join(format!("tunnel_{safe}.log"))
}

/// Spawn `cloudflared.exe` for `host` forwarding to local Apache (`127.0.0.1:http_port`).
pub fn spawn_for_host(exe: &Path, host: &Host, http_port: u16) -> anyhow::Result<(Child, PathBuf)> {
    let log = log_path(&host.name);
    let _ = std::fs::write(&log, "");
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)?;
    let err = out.try_clone()?;

    let mut cmd = hidden(exe);
    cmd.args([
        "tunnel",
        "--no-autoupdate",
        "--url",
        &format!("http://127.0.0.1:{http_port}"),
        "--http-host-header",
        &host.name,
    ]);

    let child = cmd
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .spawn()
        .with_context(|| format!("spawning {}", exe.display()))?;
    Ok((child, log))
}

/// Extract the assigned `https://<name>.trycloudflare.com` URL from a running Quick Tunnel log.
pub fn extract_url(log_file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(log_file).ok()?;
    for token in text.split_whitespace() {
        let clean = token.trim_matches(|c: char| c == '|' || c == '"' || c == '\'' || c == ',');
        if let Some(rest) = clean.strip_prefix("https://") {
            let host_part = rest.split('/').next().unwrap_or(rest);
            if host_part.ends_with(".trycloudflare.com") && host_part != "api.trycloudflare.com" {
                return Some(format!("https://{host_part}"));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_trycloudflare_url() {
        let p = std::env::temp_dir().join("nivora_cf_test.log");
        std::fs::write(
            &p,
            "2026-12-08T07:00:00Z INF |  https://mywebsite-demo.trycloudflare.com  |\n",
        )
        .unwrap();
        assert_eq!(
            extract_url(&p).as_deref(),
            Some("https://mywebsite-demo.trycloudflare.com")
        );
        let _ = std::fs::remove_file(p);
    }
}
