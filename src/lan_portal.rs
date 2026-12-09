//! Built-in Nivora LAN Portal (`http://<LAN-IP>/` & `/__nivora__/`), zero-block PowerShell
//! LAN Client Setup endpoints (`/__nivora__/setup.ps1` & `/__nivora__/dns.ps1`), and
//! Server Admin Setup script (`Nivora-Server-Admin-Setup.bat` for Windows Firewall TCP/UDP 53+80+443+8441,
//! server `hosts`, and machine-wide + Firefox HTTPS Root CA trust).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use crate::config::Settings;
use crate::process::{hidden, run_capture};
use crate::{certs, hostsfile, netinfo, paths};

/// All TCP ports that Windows Firewall must allow for LAN web & DNS access.
pub fn firewall_tcp_port_spec(settings: &Settings, lan_ports: &HashMap<String, u16>) -> String {
    let mut ports: Vec<u16> = vec![settings.http_port, settings.https_port];
    if settings.lan_dns_enabled {
        ports.push(settings.lan_dns_port);
    }
    for p in lan_ports.values() {
        if !ports.contains(p) {
            ports.push(*p);
        }
    }
    ports.sort_unstable();
    ports.dedup();
    let mut parts: Vec<String> = ports.iter().map(u16::to_string).collect();
    if settings.lan_multi_ports {
        let start = settings.lan_port_base.max(1025);
        let end = start.saturating_add(29);
        parts.push(format!("{start}-{end}"));
    }
    parts.join(",")
}

/// Ready-to-paste 1-line PowerShell command for any LAN client Windows PC.
pub fn client_setup_command(lan_ip: &str, http_port: u16) -> String {
    if http_port == 80 {
        format!("irm http://{lan_ip}/__nivora__/setup.ps1 | iex")
    } else {
        format!("irm http://{lan_ip}:{http_port}/__nivora__/setup.ps1 | iex")
    }
}

/// If Nivora is already running as Administrator, configure Windows Firewall (`profile=any`)
/// automatically for both Web (TCP) and LAN DNS (UDP/TCP 53).
pub fn try_apply_firewall_if_admin(settings: &Settings, lan_ports: &HashMap<String, u16>) -> bool {
    if !settings.listen_lan {
        return false;
    }
    let tcp_spec = firewall_tcp_port_spec(settings, lan_ports);
    let _ = run_capture(hidden("netsh").args([
        "advfirewall",
        "firewall",
        "delete",
        "rule",
        "name=Nivora Web Server",
    ]));
    let ok_tcp = run_capture(hidden("netsh").args([
        "advfirewall",
        "firewall",
        "add",
        "rule",
        "name=Nivora Web Server",
        "dir=in",
        "action=allow",
        "protocol=TCP",
        &format!("localport={tcp_spec}"),
        "profile=any",
    ]))
    .map(|(ok, _)| ok)
    .unwrap_or(false);

    // Always allow mDNS UDP 5353 so organizational `.local` domains resolve across LAN PCs
    let _ = run_capture(hidden("netsh").args([
        "advfirewall",
        "firewall",
        "delete",
        "rule",
        "name=Nivora mDNS (.local)",
    ]));
    let _ = run_capture(hidden("netsh").args([
        "advfirewall",
        "firewall",
        "add",
        "rule",
        "name=Nivora mDNS (.local)",
        "dir=in",
        "action=allow",
        "protocol=UDP",
        "localport=5353",
        "profile=any",
    ]));

    if settings.lan_dns_enabled {
        let _ = run_capture(hidden("netsh").args([
            "advfirewall",
            "firewall",
            "delete",
            "rule",
            "name=Nivora DNS Server",
        ]));
        let _ = run_capture(hidden("netsh").args([
            "advfirewall",
            "firewall",
            "add",
            "rule",
            "name=Nivora DNS Server",
            "dir=in",
            "action=allow",
            "protocol=UDP",
            &format!("localport={}", settings.lan_dns_port),
            "profile=any",
        ]));
    }
    ok_tcp
}

/// Write `Nivora-Server-Admin-Setup.bat` in `%LOCALAPPDATA%\Nivora\` so a standard-user server
/// install can right-click -> "Run as administrator" ONCE to configure:
/// 1) Machine-wide + User + Firefox HTTPS Root CA (`nivora-root-ca.crt`)
/// 2) Windows Firewall Inbound TCP & UDP rules (ports 53, 80, 443, 8441+) across ALL profiles
/// 3) Windows `hosts` (`127.0.0.1 www.mywebsite.test ...`)
pub fn write_server_admin_script(
    settings: &Settings,
    lan_ports: &HashMap<String, u16>,
) -> anyhow::Result<PathBuf> {
    let _ = certs::ensure_ca();
    let ca_path = certs::ca_cert_path();
    let tcp_spec = firewall_tcp_port_spec(settings, lan_ports);
    let dns_port = settings.lan_dns_port;
    let block_file = paths::tmp_dir().join("nivora-hosts-block.txt");
    let block = hostsfile::render_block(&hostsfile::wanted_names(settings));
    std::fs::create_dir_all(paths::tmp_dir())?;
    std::fs::write(&block_file, &block)?;

    let ps_file = paths::tmp_dir().join("nivora-server-setup.ps1");
    let mut ps = String::new();
    let _ = writeln!(ps, "$ErrorActionPreference = 'Continue'");
    let _ = writeln!(
        ps,
        "Write-Host '==> [1/3] Installing Nivora HTTPS Root CA (Windows + Firefox)...' -ForegroundColor Cyan"
    );
    let ca_escaped = ca_path.display().to_string().replace('\'', "''");
    let _ = writeln!(ps, "certutil.exe -addstore Root '{ca_escaped}' | Out-Null");
    let _ = writeln!(
        ps,
        "certutil.exe -user -addstore Root '{ca_escaped}' | Out-Null"
    );
    ps.push_str(
        "New-Item -Path 'HKLM:\\SOFTWARE\\Policies\\Mozilla\\Firefox\\Certificates' -Force | Out-Null\n\
         Set-ItemProperty -Path 'HKLM:\\SOFTWARE\\Policies\\Mozilla\\Firefox\\Certificates' -Name 'ImportEnterpriseRoots' -Type DWord -Value 1 -ErrorAction SilentlyContinue\n",
    );

    let _ = writeln!(
        ps,
        "Write-Host '==> [2/3] Opening Windows Firewall (TCP {tcp_spec}, UDP 5353 mDNS .local & UDP {dns_port}) on Domain/Private/Public...' -ForegroundColor Cyan"
    );
    let _ = writeln!(
        ps,
        "netsh.exe advfirewall firewall delete rule name=\"Nivora Web Server\" | Out-Null"
    );
    let _ = writeln!(
        ps,
        "netsh.exe advfirewall firewall add rule name=\"Nivora Web Server\" dir=in action=allow protocol=TCP localport={tcp_spec} profile=any | Out-Null"
    );
    let _ = writeln!(
        ps,
        "netsh.exe advfirewall firewall delete rule name=\"Nivora mDNS (.local)\" | Out-Null"
    );
    let _ = writeln!(
        ps,
        "netsh.exe advfirewall firewall add rule name=\"Nivora mDNS (.local)\" dir=in action=allow protocol=UDP localport=5353 profile=any | Out-Null"
    );
    let _ = writeln!(
        ps,
        "netsh.exe advfirewall firewall delete rule name=\"Nivora DNS Server\" | Out-Null"
    );
    let _ = writeln!(
        ps,
        "netsh.exe advfirewall firewall add rule name=\"Nivora DNS Server\" dir=in action=allow protocol=UDP localport={dns_port} profile=any | Out-Null"
    );

    let _ = writeln!(
        ps,
        "Write-Host '==> [3/3] Updating Windows hosts file for local custom domains...' -ForegroundColor Cyan"
    );
    let _ = writeln!(
        ps,
        "$hostsPath = Join-Path $env:SystemRoot 'System32\\drivers\\etc\\hosts'"
    );
    let _ = writeln!(
        ps,
        "$blockPath = '{}'",
        block_file.display().to_string().replace('\'', "''")
    );
    ps.push_str(
        r##"$begin = '# >>> Nivora managed hosts (do not edit inside this block) >>>'
$end = '# <<< Nivora managed hosts <<<'
$raw = if (Test-Path $hostsPath) { Get-Content -LiteralPath $hostsPath -Raw -ErrorAction SilentlyContinue } else { '' }
if ($null -eq $raw) { $raw = '' }
$lines = $raw -split "\r?\n"
$kept = New-Object System.Collections.Generic.List[string]
$inside = $false
foreach ($ln in $lines) {
    $t = $ln.Trim()
    if ($t -eq $begin) { $inside = $true; continue }
    if ($t -eq $end) { $inside = $false; continue }
    if (-not $inside) { $kept.Add($ln) }
}
while ($kept.Count -gt 0 -and $kept[$kept.Count - 1].Trim() -eq '') { $kept.RemoveAt($kept.Count - 1) }
$block = if (Test-Path $blockPath) { (Get-Content -LiteralPath $blockPath -Raw).Trim() } else { '' }
if ($block -ne '') {
    $kept.Add('')
    $kept.Add($block)
}
$final = ($kept -join "`r`n") + "`r`n"
Set-ItemProperty -LiteralPath $hostsPath -Name IsReadOnly -Value $false -ErrorAction SilentlyContinue
[System.IO.File]::WriteAllText($hostsPath, $final, [System.Text.UTF8Encoding]::new($false))
ipconfig.exe /flushdns | Out-Null
Write-Host ''
Write-Host 'SUCCESS! Server HTTPS CA, Windows Firewall (Web + LAN DNS), and hosts file are configured.' -ForegroundColor Green
Write-Host 'Restart Chrome / Edge / Firefox if it was already open.' -ForegroundColor Yellow
"##,
    );
    std::fs::write(&ps_file, ps)?;

    let bat_path = paths::server_admin_script();
    let bat = format!(
        "@echo off\r\n\
         chcp 65001 >nul\r\n\
         title Nivora Server Setup (HTTPS + Firewall + DNS + Hosts)\r\n\
         net session >nul 2>&1\r\n\
         if %errorLevel% neq 0 (\r\n\
             echo =====================================================================\r\n\
             echo  [!] กรุณาคลิกขวาที่ไฟล์ Nivora-Server-Admin-Setup.bat\r\n\
             echo      แล้วเลือก \"Run as administrator\" ^(รันในฐานะผู้ดูแลระบบ^)\r\n\
             echo =====================================================================\r\n\
             pause\r\n\
             exit /b 1\r\n\
         )\r\n\
         powershell.exe -NoProfile -ExecutionPolicy Bypass -File \"{}\"\r\n\
         echo.\r\n\
         pause\r\n",
        ps_file.display()
    );
    std::fs::write(&bat_path, bat)?;
    Ok(bat_path)
}

/// Generate `%LOCALAPPDATA%\Nivora\portal\` containing:
/// * `index.html` — lists ALL active sites + 1-click Copy PowerShell command
/// * `setup.ps1` — clean, zero-obfuscation PowerShell script (`irm http://<IP>/__nivora__/setup.ps1 | iex`)
///   that installs HTTPS Root CA (eliminating "Not secure") and maps all `.test` links on LAN client PCs
/// * `dns.ps1` — optional 1-line script to point a LAN client PC's network adapter DNS to Nivora's DNS Server
/// * `nivora-root-ca.crt` — downloadable Root CA certificate for iOS / Android / macOS
pub fn generate_portal(
    settings: &Settings,
    lan_ports: &HashMap<String, u16>,
    lan_ips: &[String],
    has_pma: bool,
    dns_running: bool,
) -> anyhow::Result<PathBuf> {
    let dir = paths::portal_dir();
    std::fs::create_dir_all(&dir)?;

    let ca_pem = if certs::ca_exists() {
        let pem = std::fs::read_to_string(certs::ca_cert_path()).unwrap_or_default();
        let _ = std::fs::write(dir.join("nivora-root-ca.crt"), &pem);
        pem
    } else {
        String::new()
    };

    let primary_ip = lan_ips
        .first()
        .cloned()
        .unwrap_or_else(|| "127.0.0.1".to_string());

    // Collect all custom domain names (`www.mywebsite.test`, `mywebsite.test`, etc.)
    let mut client_domains: Vec<String> = Vec::new();
    for h in settings.enabled_hosts() {
        for n in settings.effective_host_names(h) {
            let lower = n.to_lowercase();
            if lower != "localhost"
                && !lower.ends_with(".localhost")
                && lower.parse::<std::net::IpAddr>().is_err()
                && !client_domains.contains(&lower)
            {
                client_domains.push(lower);
            }
        }
    }

    // 1. Clean, transparent `setup.ps1` (no Base64, no `.bat` browser block!)
    let setup_ps1 = build_client_setup_ps1(&primary_ip, settings.http_port, &client_domains, &ca_pem);
    std::fs::write(dir.join("setup.ps1"), setup_ps1)?;

    // 2. Clean `dns.ps1` (points client adapter Primary DNS to Nivora's built-in LAN DNS Server + trusts CA)
    let dns_ps1 = build_client_dns_ps1(&primary_ip, &ca_pem);
    std::fs::write(dir.join("dns.ps1"), dns_ps1)?;

    // Build JSON array of active hosts for `portal/index.html`
    let mut sites_json = Vec::new();
    let mut ordered: Vec<_> = settings.enabled_hosts().collect();
    ordered.sort_by_key(|h| if h.name == "localhost" { 1 } else { 0 });

    for h in ordered {
        let lan_port = lan_ports.get(&h.name).copied().unwrap_or(0);
        let runtime = if h.is_python() { "Python" } else { "PHP / Web" };
        let aliases = settings
            .effective_host_names(h)
            .into_iter()
            .filter(|n| !n.eq_ignore_ascii_case(&h.name))
            .collect::<Vec<_>>();
        sites_json.push(serde_json::json!({
            "name": h.name,
            "local_domain": netinfo::host_mdns_alias(&h.name).unwrap_or_default(),
            "aliases": aliases,
            "runtime": runtime,
            "ssl": h.ssl,
            "lan_port": lan_port,
            "suffix": h.mount_suffix(),
            "stem": netinfo::domain_without_tld(&h.name),
            "http_port": settings.http_port,
            "https_port": settings.https_port,
        }));
    }

    let payload = serde_json::json!({
        "server_ips": lan_ips,
        "primary_ip": primary_ip,
        "http_port": settings.http_port,
        "https_port": settings.https_port,
        "dns_running": dns_running,
        "dns_port": settings.lan_dns_port,
        "has_pma": has_pma,
        "has_ca": !ca_pem.is_empty(),
        "client_domains": client_domains,
        "sites": sites_json,
    });
    let json_str = serde_json::to_string(&payload)?.replace("</", "<\\/");

    let html = render_portal_html(&json_str);
    std::fs::write(dir.join("index.html"), html)?;
    Ok(dir)
}

fn build_client_setup_ps1(
    default_ip: &str,
    http_port: u16,
    domains: &[String],
    ca_pem: &str,
) -> String {
    let mut ps = String::new();
    let _ = writeln!(ps, "# Nivora LAN Client Setup — Trusts HTTPS Root CA & registers server domains");
    let _ = writeln!(ps, "$ErrorActionPreference = 'Continue'");
    let _ = writeln!(
        ps,
        "$serverIp = if ($s) {{ $s }} else {{ '{}' }}",
        default_ip.replace('\'', "")
    );
    let cmd_hint = client_setup_command(default_ip, http_port);

    ps.push_str(
        "$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)\n",
    );

    if !ca_pem.trim().is_empty() {
        let _ = writeln!(
            ps,
            "$caPem = @'\n{}\n'@",
            ca_pem.trim().replace("\r\n", "\n")
        );
        ps.push_str(
            r##"$tmpCa = Join-Path $env:TEMP 'nivora-lan-root-ca.crt'
[System.IO.File]::WriteAllText($tmpCa, $caPem, [System.Text.Encoding]::ASCII)
Write-Host ''
Write-Host '==> [1/2] Installing Nivora HTTPS Certificate (fixes "Not secure")...' -ForegroundColor Cyan
if ($isAdmin) {
    if (Get-Command Import-Certificate -ErrorAction SilentlyContinue) {
        Import-Certificate -FilePath $tmpCa -CertStoreLocation 'Cert:\LocalMachine\Root' | Out-Null
    } else {
        certutil.exe -addstore Root $tmpCa | Out-Null
    }
    New-Item -Path 'HKLM:\SOFTWARE\Policies\Mozilla\Firefox\Certificates' -Force | Out-Null
    Set-ItemProperty -Path 'HKLM:\SOFTWARE\Policies\Mozilla\Firefox\Certificates' -Name 'ImportEnterpriseRoots' -Type DWord -Value 1 -ErrorAction SilentlyContinue
}
if (Get-Command Import-Certificate -ErrorAction SilentlyContinue) {
    Import-Certificate -FilePath $tmpCa -CertStoreLocation 'Cert:\CurrentUser\Root' | Out-Null
} else {
    certutil.exe -user -addstore Root $tmpCa | Out-Null
}
New-Item -Path 'HKCU:\SOFTWARE\Policies\Mozilla\Firefox\Certificates' -Force | Out-Null
Set-ItemProperty -Path 'HKCU:\SOFTWARE\Policies\Mozilla\Firefox\Certificates' -Name 'ImportEnterpriseRoots' -Type DWord -Value 1 -ErrorAction SilentlyContinue
Write-Host '    [OK] HTTPS Root Certificate trusted!' -ForegroundColor Green
"##,
        );
    }

    let dom_literals: Vec<String> = domains
        .iter()
        .map(|d| format!("'{}'", d.replace('\'', "")))
        .collect();
    let _ = writeln!(ps, "$domains = @({})", dom_literals.join(", "));
    let _ = writeln!(ps, "$cmdHint = '{}'", cmd_hint.replace('\'', "''"));

    ps.push_str(
        r##"if (-not $isAdmin) {
    Write-Host ''
    Write-Host '[!] ยังไม่ได้รันในโหมดผู้ดูแลระบบ (Administrator) จึงยังไม่ได้บันทึกชื่อโดเมน .test ลงไฟล์ Windows hosts' -ForegroundColor Yellow
    Write-Host '    กรุณาคลิกขวาเปิด PowerShell แบบ "Run as administrator" แล้ววางคำสั่งเดิมอีกครั้ง:' -ForegroundColor Yellow
    Write-Host "    $cmdHint" -ForegroundColor White
    return
}

Write-Host "==> [2/2] Registering Nivora LAN domains -> $serverIp in Windows hosts..." -ForegroundColor Cyan
$hostsPath = Join-Path $env:SystemRoot 'System32\drivers\etc\hosts'
$begin = "# >>> Nivora LAN Server ($serverIp) >>>"
$end = "# <<< Nivora LAN Server ($serverIp) <<<"
$raw = if (Test-Path $hostsPath) { Get-Content -LiteralPath $hostsPath -Raw -ErrorAction SilentlyContinue } else { '' }
if ($null -eq $raw) { $raw = '' }
$lines = $raw -split "\r?\n"
$kept = New-Object System.Collections.Generic.List[string]
$inside = $false
foreach ($ln in $lines) {
    $t = $ln.Trim()
    if ($t -eq $begin) { $inside = $true; continue }
    if ($t -eq $end) { $inside = $false; continue }
    if (-not $inside) { $kept.Add($ln) }
}
while ($kept.Count -gt 0 -and $kept[$kept.Count - 1].Trim() -eq '') { $kept.RemoveAt($kept.Count - 1) }
if ($domains.Count -gt 0) {
    $kept.Add('')
    $kept.Add($begin)
    foreach ($d in $domains) { $kept.Add("$serverIp`t$d") }
    $kept.Add($end)
}
$final = ($kept -join "`r`n") + "`r`n"
Set-ItemProperty -LiteralPath $hostsPath -Name IsReadOnly -Value $false -ErrorAction SilentlyContinue
[System.IO.File]::WriteAllText($hostsPath, $final, [System.Text.UTF8Encoding]::new($false))
ipconfig.exe /flushdns | Out-Null

Write-Host ''
Write-Host '=======================================================================' -ForegroundColor Green
Write-Host "  ตั้งค่าสำเร็จ! (HTTPS ปลอดภัย + เปิดลิงก์โดเมนจากเซิร์ฟเวอร์ $serverIp ได้ทันที)" -ForegroundColor Green
Write-Host '=======================================================================' -ForegroundColor Green
foreach ($d in $domains) {
    Write-Host "  -> https://$d/" -ForegroundColor Yellow
}
Write-Host "  -> https://$serverIp/" -ForegroundColor Yellow
Write-Host ''
Write-Host 'สำคัญ: กรุณาปิดโปรแกรม Chrome / Edge ทั้งหมดแล้วเปิดใหม่ 1 ครั้ง เพื่อให้เครื่องหมาย 🔒 ปลอดภัยทำงานทันที' -ForegroundColor Cyan
"##,
    );
    ps
}

fn build_client_dns_ps1(default_ip: &str, ca_pem: &str) -> String {
    let mut ps = String::new();
    let _ = writeln!(ps, "# Nivora Automatic LAN DNS + HTTPS Setup");
    let _ = writeln!(ps, "$ErrorActionPreference = 'Continue'");
    let _ = writeln!(
        ps,
        "$serverIp = if ($s) {{ $s }} else {{ '{}' }}",
        default_ip.replace('\'', "")
    );
    if !ca_pem.trim().is_empty() {
        let _ = writeln!(
            ps,
            "$caPem = @'\n{}\n'@",
            ca_pem.trim().replace("\r\n", "\n")
        );
        ps.push_str(
            r##"$tmpCa = Join-Path $env:TEMP 'nivora-lan-root-ca.crt'
[System.IO.File]::WriteAllText($tmpCa, $caPem, [System.Text.Encoding]::ASCII)
if (Get-Command Import-Certificate -ErrorAction SilentlyContinue) {
    Import-Certificate -FilePath $tmpCa -CertStoreLocation 'Cert:\LocalMachine\Root' -ErrorAction SilentlyContinue | Out-Null
    Import-Certificate -FilePath $tmpCa -CertStoreLocation 'Cert:\CurrentUser\Root' -ErrorAction SilentlyContinue | Out-Null
} else {
    certutil.exe -addstore Root $tmpCa | Out-Null
    certutil.exe -user -addstore Root $tmpCa | Out-Null
}
"##,
        );
    }
    ps.push_str(
        r##"$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    Write-Host 'กรุณาเปิด PowerShell แบบ Run as administrator ก่อนรันคำสั่งตั้งค่า DNS' -ForegroundColor Yellow
    return
}
$adapters = Get-NetIPConfiguration | Where-Object { $_.IPv4DefaultGateway -ne $null -and $_.NetAdapter.Status -eq 'Up' }
foreach ($a in $adapters) {
    $idx = $a.InterfaceIndex
    $existing = (Get-DnsClientServerAddress -InterfaceIndex $idx -AddressFamily IPv4).ServerAddresses | Where-Object { $_ -ne $serverIp }
    $fallback = if ($existing -and $existing.Count -gt 0) { $existing[0] } else { '8.8.8.8' }
    Set-DnsClientServerAddress -InterfaceIndex $idx -ServerAddresses @($serverIp, $fallback)
    Write-Host "[OK] ตั้งค่า DNS ของการ์ดเครือข่าย '$($a.InterfaceAlias)' -> Primary: $serverIp, Secondary: $fallback" -ForegroundColor Green
}
ipconfig.exe /flushdns | Out-Null
Write-Host 'สำเร็จ! เครื่องนี้จะรู้จักทุกลิงก์ที่จัดการใน Nivora อัตโนมัติ (รวมถึงลิงก์ใหม่ในอนาคต) พร้อม HTTPS ปลอดภัย!' -ForegroundColor Cyan
"##,
    );
    ps
}

fn render_portal_html(json_payload: &str) -> String {
    r###"<!doctype html>
<html lang="th">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Nivora LAN Portal — รายชื่อลิงก์เว็บไซต์และตั้งค่า HTTPS วง LAN</title>
<style>
  :root {
    --bg: #0b1120; --surface: #131c2e; --card: #182338; --border: #263552;
    --accent: #38bdf8; --green: #22c55e; --gold: #facc15; --text: #f1f5f9; --muted: #94a3b8;
  }
  * { box-sizing: border-box; }
  body { font-family: system-ui, "Segoe UI", Tahoma, sans-serif; background: var(--bg); color: var(--text); margin: 0; padding: 28px 16px 56px; }
  .wrap { max-width: 980px; margin: 0 auto; }
  header { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px; padding-bottom: 18px; border-bottom: 1px solid var(--border); margin-bottom: 22px; }
  h1 { margin: 0; font-size: 23px; color: var(--text); display: flex; align-items: center; gap: 10px; }
  .brand-dot { color: var(--accent); }
  .pills { display: flex; gap: 8px; flex-wrap: wrap; }
  .pill { background: var(--surface); border: 1px solid var(--border); padding: 6px 13px; border-radius: 999px; font-family: ui-monospace, Consolas, monospace; font-size: 13px; color: var(--green); }
  .setup-card { background: linear-gradient(145deg, #152342 0%, #131c2e 100%); border: 1px solid #3b82f6; border-radius: 14px; padding: 20px 22px; margin-bottom: 26px; }
  .setup-card h2 { margin: 0 0 8px; font-size: 17px; color: #93c5fd; }
  .setup-card p { margin: 0 0 12px; font-size: 14px; color: #cbd5e1; line-height: 1.6; }
  .cmd-box { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; background: #090e1a; border: 1px solid var(--border); border-radius: 10px; padding: 10px 12px; margin-bottom: 12px; }
  .cmd-text { flex: 1; min-width: 240px; font-family: ui-monospace, Consolas, monospace; font-size: 13.5px; color: var(--gold); user-select: all; word-break: break-all; }
  .btn-row { display: flex; flex-wrap: wrap; gap: 9px; }
  a.btn, button.btn {
    display: inline-flex; align-items: center; gap: 7px; padding: 8px 14px; border-radius: 8px;
    font-size: 13px; font-weight: 600; text-decoration: none; cursor: pointer; border: 1px solid transparent;
    transition: opacity .12s ease;
  }
  a.btn:hover, button.btn:hover { opacity: .9; }
  .btn-primary { background: var(--accent); color: #082f49; }
  .btn-green { background: var(--green); color: #052e16; }
  .btn-outline { background: var(--surface); color: var(--text); border-color: var(--border); }
  .section-title { font-size: 16px; font-weight: 700; margin: 0 0 14px; color: var(--text); }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(440px, 1fr)); gap: 14px; }
  @media (max-width: 520px) { .grid { grid-template-columns: 1fr; } }
  .site-card { background: var(--card); border: 1px solid var(--border); border-radius: 12px; padding: 16px 18px; display: flex; flex-direction: column; gap: 10px; }
  .site-top { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .site-name { font-size: 17px; font-weight: 700; color: #f8fafc; word-break: break-all; }
  .badges { display: flex; gap: 6px; flex-shrink: 0; }
  .badge { font-size: 11px; font-weight: 600; padding: 3px 9px; border-radius: 999px; }
  .b-https { background: rgba(34,197,94,.16); color: #4ade80; border: 1px solid rgba(34,197,94,.35); }
  .b-py { background: rgba(250,204,21,.16); color: var(--gold); border: 1px solid rgba(250,204,21,.35); }
  .b-php { background: rgba(56,189,248,.16); color: var(--accent); border: 1px solid rgba(56,189,248,.35); }
  .muted { color: var(--muted); font-size: 12.5px; }
  code { background: #090e1a; padding: 2px 6px; border-radius: 5px; font-family: ui-monospace, Consolas, monospace; font-size: 12px; }
  footer { margin-top: 36px; text-align: center; font-size: 12.5px; color: var(--muted); }
  footer a { color: var(--accent); text-decoration: none; }
</style>
</head>
<body>
<div class="wrap">
  <header>
    <div>
      <h1><span class="brand-dot">&#9889;</span> Nivora LAN Server Portal</h1>
      <div class="muted">ศูนย์รวมลิงก์เว็บไซต์และระบบตั้งค่า HTTPS สำหรับเครื่องในวง LAN</div>
    </div>
    <div class="pills">
      <div class="pill" id="server-ip-pill">IP</div>
      <div class="pill" id="dns-pill" style="display:none">DNS :53 Active</div>
    </div>
  </header>

  <section class="setup-card">
    <h2>&#128274; ตั้งค่าเครื่องนี้ให้เปิดลิงก์โดเมนจริง (เช่น <code>https://www.mywebsite.test</code>) และแก้แจ้งเตือน "Not secure"</h2>
    <p>
      เปิดโปรแกรม <strong>PowerShell แบบ Run as administrator</strong> บนเครื่องคอมพิวเตอร์นี้ แล้วคัดลอกคำสั่งบรรทัดเดียวด้านล่างไปวางแล้วกด Enter
      (จะติดตั้งใบรับรอง HTTPS ของเซิร์ฟเวอร์ให้ขึ้น &#128274; ปลอดภัย และผูกชื่อลิงก์ทั้งหมดให้อัตโนมัติโดยไม่ถูกบล็อกไฟล์ดาวน์โหลด):
    </p>
    <div class="cmd-box">
      <div class="cmd-text" id="ps-cmd">irm ...</div>
      <button class="btn btn-green" id="btn-copy-cmd">&#128203; คัดลอกคำสั่ง</button>
    </div>
    <div class="btn-row">
      <button class="btn btn-outline" id="btn-copy-dns" style="display:none">&#127760; คัดลอกคำสั่งชี้ DNS อัตโนมัติ (รองรับลิงก์ใหม่ในอนาคต)</button>
      <a class="btn btn-outline" href="/nivora-ca.crt">&#128274; ดาวน์โหลดใบรับรอง HTTPS (nivora-ca.crt สำหรับมือถือ / Mac)</a>
      <a class="btn btn-outline" id="btn-pma" href="/phpmyadmin/" style="display:none">&#128451; เปิด phpMyAdmin</a>
    </div>
  </section>

  <div class="section-title">เว็บไซต์และโปรเจกต์ที่เปิดใช้งานอยู่บนเซิร์ฟเวอร์</div>
  <div class="grid" id="sites-grid"></div>

  <footer>
    Powered by <a href="https://github.com/i7anStudio/nivora" target="_blank">Nivora</a> &mdash;
    Created by <a href="https://github.com/i7anStudio" target="_blank">i7anStudio</a>
  </footer>
</div>

<script>
const DATA = __NIVORA_PORTAL_DATA__;
(function() {
  const host = window.location.hostname || DATA.primary_ip;
  const isIp = /^\d+\.\d+\.\d+\.\d+$/.test(host);
  const lanIp = isIp ? host : DATA.primary_ip;
  document.getElementById('server-ip-pill').textContent = 'Server: ' + lanIp;
  if (DATA.has_pma) document.getElementById('btn-pma').style.display = 'inline-flex';
  if (DATA.dns_running) {
    const dp = document.getElementById('dns-pill');
    dp.style.display = 'inline-flex';
    dp.textContent = 'LAN DNS: ' + lanIp + ':' + DATA.dns_port;
    document.getElementById('btn-copy-dns').style.display = 'inline-flex';
  }

  const portPart = (DATA.http_port && DATA.http_port !== 80) ? (':' + DATA.http_port) : '';
  const prefixVar = (lanIp !== DATA.primary_ip) ? ("$s='" + lanIp + "'; ") : '';
  const setupCmd = prefixVar + 'irm http://' + lanIp + portPart + '/__nivora__/setup.ps1 | iex';
  const dnsCmd = prefixVar + 'irm http://' + lanIp + portPart + '/__nivora__/dns.ps1 | iex';
  document.getElementById('ps-cmd').textContent = setupCmd;

  function copyTextSafe(text, btn, doneLabel) {
    const orig = btn.innerHTML;
    function flash() {
      btn.innerHTML = doneLabel;
      setTimeout(function() { btn.innerHTML = orig; }, 2200);
    }
    if (navigator.clipboard && window.isSecureContext) {
      navigator.clipboard.writeText(text).then(flash);
      return;
    }
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.focus();
    ta.select();
    try { document.execCommand('copy'); flash(); } catch (_) {}
    document.body.removeChild(ta);
  }

  document.getElementById('btn-copy-cmd').addEventListener('click', function() {
    copyTextSafe(setupCmd, this, '&#10004; คัดลอกคำสั่งแล้ว!');
  });
  document.getElementById('btn-copy-dns').addEventListener('click', function() {
    copyTextSafe(dnsCmd, this, '&#10004; คัดลอกคำสั่ง DNS แล้ว!');
  });

  function fmtUrl(proto, domain, port, suffix) {
    const defPort = (proto === 'https') ? 443 : 80;
    const p = (port && port !== defPort) ? (':' + port) : '';
    return proto + '://' + domain + p + (suffix || '/');
  }

  const grid = document.getElementById('sites-grid');
  DATA.sites.forEach(function(s) {
    const card = document.createElement('div');
    card.className = 'site-card';
    const proto = s.ssl ? 'https' : 'http';
    const stdPort = s.ssl ? s.https_port : s.http_port;
    const domainUrl = fmtUrl(proto, s.name, stdPort, s.suffix);
    const directUrl = s.lan_port
      ? fmtUrl(proto, lanIp, s.lan_port, s.suffix)
      : fmtUrl(proto, lanIp, stdPort, s.suffix);
    const sslipDomain = (s.name.toLowerCase() === 'localhost')
      ? lanIp
      : (s.stem + '.' + lanIp + '.sslip.io');
    const sslipUrl = fmtUrl(proto, sslipDomain, stdPort, s.suffix);

    const rtClass = (s.runtime === 'Python') ? 'b-py' : 'b-php';
    const sslBadge = s.ssl ? '<span class="badge b-https">HTTPS &#128274;</span>' : '';
    const aliasText = (s.aliases && s.aliases.length)
      ? ('<div class="muted">โดเมนสำรอง: <code>' + s.aliases.join('</code>, <code>') + '</code></div>')
      : '';

    let buttons = '';
    if (s.local_domain) {
      const localUrl = fmtUrl(proto, s.local_domain, stdPort, s.suffix);
      buttons += '<a class="btn btn-primary" href="' + localUrl + '">&#127760; ' + s.local_domain + s.suffix + ' (ไม่ต้องติดตั้งเพิ่ม)</a>';
    }
    if (!s.local_domain || s.local_domain.toLowerCase() !== s.name.toLowerCase()) {
      buttons += '<a class="btn btn-outline" href="' + domainUrl + '">&#128279; ' + s.name + s.suffix + '</a>';
    }
    if (s.lan_port) {
      buttons += '<a class="btn btn-green" href="' + directUrl + '">&#9654; IP สำรอง (' + lanIp + ':' + s.lan_port + ')</a>';
    }

    card.innerHTML =
      '<div class="site-top">' +
        '<div class="site-name">' + s.name + '</div>' +
        '<div class="badges">' + sslBadge + '<span class="badge ' + rtClass + '">' + s.runtime + '</span></div>' +
      '</div>' +
      aliasText +
      '<div class="btn-row">' + buttons + '</div>';
    grid.appendChild(card);
  });
})();
</script>
</body>
</html>
"###
    .replace("__NIVORA_PORTAL_DATA__", json_payload)
}
