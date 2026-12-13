# Changelog

All notable changes to **Nivora** will be documented in this file.  
Format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.5.2] - 2026-12-13

### Added & Fixed
- **🐍 Multi-Mode & Multi-Port Python Runner (`src/config.rs`, `src/python.rs`, `src/services.rs`, `src/ui.rs`)**:
  - Added **`Python Script (.venv + python run.py)`** preset alongside `Auto`, `Flask`, `FastAPI`, `Django`, `Streamlit`, and `Custom Command`.
  - Auto-detects `run.py` (preferring `run.py` over Nivora's starter template if present) and supports pasted `.venv\Scripts\activate && python run.py` chains.
  - Starts **MySQL before auto-start Python apps** in `StartAll` / `RestartAll` so database-backed Python apps (`pymysql`, SQLAlchemy) connect immediately on startup, and increased Python startup timeout to 45s.
  - Passes `FLASK_RUN_PORT`, `FLASK_RUN_HOST`, and `--no-reload` for clean single-process background Flask execution, and validates against duplicate manual Python ports when running multiple Python apps simultaneously.
- **🔧 Apache Python Proxy & Starter Template Fixes (`src/apache.rs`, `src/sites.rs`)**:
  - Added `disablereuse=On`, `SetEnv proxy-initial-not-pooled 1`, and `SetEnv proxy-nokeepalive 1` on Python `ProxyPass` directives to prevent `502 Proxy Error: Error reading from remote server` on Windows.
  - Fixed CSS brace escaping inside `starter_python_app` f-string in `src/sites.rs` (`NameError: name 'font' is not defined` on `GET /`).

## [0.5.1] - 2026-12-12

### Improved
- **🐍 Enhanced Python `.deps` & Flask Runner (`src/python.rs`, `src/ui.rs`)**:
  - Automatically detects project-local `.deps` / `deps` / `.lib` dependency folders and adds them to `PYTHONPATH` (with a live detection indicator in the Host editor).
  - Supports pasting PowerShell environment syntax (e.g. `$env:PYTHONPATH = '.deps'`) as well as `.env` `KEY=VALUE` lines in Environment Variables.
  - Auto-detects Flask apps in `app.py` (even when `if __name__ == "__main__": app.run()` is present) and runs `python -m flask --app app.py run --host 127.0.0.1 --port <port>`.
  - Normalizes pasted `python -m flask --app app.py run` / `uvicorn` commands in **Custom** or **Auto** mode by stripping the leading `python` prefix and appending `--host 127.0.0.1 --port <port>`.

## [0.5.0] - 2026-12-08

### Added
- **🗄 Built-in MySQL Database Manager (`src/mysql.rs`, `src/ui.rs`)**:
  - New **Databases (`🗄 จัดการฐานข้อมูล`)** tab: list all schemas with table counts and size (MB), create `utf8mb4` databases with optional dedicated per-database user & password, export to `.sql` (`mysqldump`), import `.sql` dumps, and drop non-system databases safely with confirmation.
  - Real-time `UiEvent` feedback from the supervisor to the UI (including persisting MySQL `root` password changes automatically).
- **🌐 Native Organizational LAN `.local` mDNS Responder (`src/mdns.rs`)**:
  - Pure-Rust RFC 6762 Multicast DNS responder on `UDP 224.0.0.251:5353` (`SO_REUSEADDR` coexisting with Windows `dnscache`, Chrome, Edge, and Bonjour) with negative `NSEC` IPv6 handling (`< 2 ms` resolution).
  - Enables free custom domain names across organizational LANs (e.g. `https://mywebsite.local/` and `http://mywebsite.local/`) on Windows 10/11, macOS, iOS, and Android **with zero Token, zero domain purchase, zero router config, and zero client installation**.
  - Automatic `.local` Apache `ServerAlias`, SSL X.509 `Subject Alternative Name` (`DNS:<project>.local`), and Windows Firewall `UDP 5353` rule (`Nivora mDNS (.local)`).
  - Built-in HSTS preload warning against `.dev` / `.app` TLDs (which Chrome blocks for internal SSL) plus 1-click **`⚡ เปลี่ยนเป็น .local`** domain converter.

### Changed
- **✨ Simplified Token-Free LAN Sharing UI (`src/ui.rs`)**:
  - Removed all Token configuration complexity (DuckDNS Token, Cloudflare Named Tunnel Token) and condensed **`🚀 แชร์เว็บ & วง LAN`** into a clean, single-card 1-switch `.local` organizational domain table with a collapsed advanced IT section.

## [0.4.0] - 2026-12-08

### Added
- **🚀 Zero-Client-Install HTTPS Sharing (`src/tunnel.rs`, `src/acme.rs`)**:
  - **1-Click Cloudflare HTTPS Tunnel**: Automatically downloads/runs official `cloudflared.exe` inside a Windows Job Object to publish any active site on a 100% browser-trusted `https://*.trycloudflare.com` (or Named Tunnel custom domain) URL — accessible from any PC or mobile device inside or outside the LAN with **zero client installation**.
  - **1-Click Let's Encrypt Real SSL for Private LAN (DuckDNS `DNS-01`)**: Issues genuine Let's Encrypt certificates mapped directly to the server's private LAN IP (`192.168.x.x`) without router port forwarding, plus support for attaching custom commercial SSL `.crt`/`.key` files per host.
- **☀ Crisp High-Contrast Light Studio Theme & Non-Overlapping Layout (`src/ui.rs`)**:
  - Default clean Light Mode (`☀ โทนสว่าง`) with locked `egui::Theme` (eliminating Windows OS theme desync where dark text rendered on dark cards), plus optional 1-click Dark Mode (`🌙 โทนมืด`).
  - Rebuilt Dashboard into spacious 2x2 service cards with 2-column `Grid` key-value rows, `show_inside` sidebar footer panels, and two-row page headers so labels and buttons never collide or overlap.

## [0.3.0] - 2026-12-08

### Added
- **🌐 Built-in Nivora LAN DNS Server (`src/dns.rs`)**: Native UDP & TCP DNS Server + Upstream Forwarder on Port 53 (similar to MAMP PRO's NAMO) that automatically resolves all active Nivora custom domains (`www.mywebsite.test`, `mywebsite.test`, etc.) across the LAN with live zero-downtime hot-reloading and RFC 4074 `NODATA` IPv6 handling.
- **⚡ Zero-Block 1-Line PowerShell LAN Client Setup (`/__nivora__/setup.ps1` & `/__nivora__/dns.ps1`)**: Replaces `.bat` downloads (which browsers/SmartScreen block) with a clean, transparent `irm http://<LAN-IP>/__nivora__/setup.ps1 | iex` command that installs the server's HTTPS Root CA into Windows + Firefox (eliminating `"Not secure"`) and registers all custom domains on any LAN client PC in seconds.
- **🎨 Redesigned Studio Desktop UI (`src/ui.rs`)**: New structured left sidebar navigation, refined slate dark theme, search/runtime filters on the Websites table, path shortening with hover tooltips, collapsible bottom activity drawer, and a dedicated **📡 LAN & DNS Server** page organized into clear numbered cards.

## [0.2.1] - 2026-12-08

### Added
- **🗂 Built-in LAN Server Portal (`src/lan_portal.rs`)**: Opening `http://<LAN-IP>/`, `https://<LAN-IP>/`, or `/__nivora__/` from any device on the LAN now displays an all-sites directory listing every active PHP & Python project on the server (instead of opening only a single VirtualHost).
- **🔌 Dedicated Per-Site LAN Ports (`:8441`, `:8442`, ...)**: Every enabled host automatically receives a conflict-free dedicated LAN port so all projects can be accessed directly via `<LAN-IP>:<port>` even on offline LANs with no DNS or `hosts` file access.
- **🔒 1-Click LAN Client & Server Setup Scripts**:
  - `Nivora-Client-Setup.bat` (downloadable right from `http://<LAN-IP>/`) installs the server's HTTPS Root CA into Windows Trusted Root (eliminating `"Not secure"`) and maps all `.test` domains (`www.mywebsite.test`, etc.) to the server's LAN IP in one step; `/nivora-ca.crt` provides direct CA download for iOS, Android, macOS, and Firefox.
  - `Nivora-Server-Admin-Setup.bat` + automatic Admin Firewall rule configures Windows Firewall (`Domain,Private,Public`), server `hosts`, and machine-wide HTTPS CA trust on the server.
- **Prominent HTTPS Trust Banner**: Alerts immediately on Dashboard & Hosts tab when HTTPS is enabled on any host while the Root CA is not yet trusted on the local machine.

### Fixed
- **Multi-label `www.*` Domain Collision (`src/netinfo.rs`)**: Fixed `www.mywebsite.test` previously stripping to `www` (colliding across multiple `www.*.test` sites); now preserves full prefixes (`www.mywebsite.<IP>.sslip.io`, `www.mywebsite.localhost`) and automatically pairs `www.<domain>` <-> `<domain>`.
- **Broken `http://<LAN-IP>/` When `force_https` Is Enabled (`src/apache.rs`)**: Replaced hardcoded `Redirect 302` to `https://<host.name>/` with `mod_rewrite` preserving the incoming `%{HTTP_HOST}` (IP or domain) while keeping `/__nivora__/` and `/nivora-ca.crt` accessible over plain HTTP.
- **Standards-Compliant X.509 Leaf Certificates (`src/certs.rs`)**: Set leaf lifetime to 397 days (< 398-day browser limit), ECDSA `DigitalSignature` key usage (RFC 5480), explicit `BasicConstraints: CA=FALSE`, `AuthorityKeyIdentifier`, full PEM chain, and automatic inclusion of all active LAN IPs in SANs.

## [0.2.0] - 2026-12-07

### Added
- **🐍 Managed Python Web Projects (`src/python.rs`)**: Run Python web apps (FastAPI/Uvicorn, Flask, Django, Streamlit, or custom scripts) directly inside Nivora with zero external terminal windows.
  - Supports custom domains & sub-path mounting (e.g. `https://myproject.test/` or `https://myproject.test/xxxxx`) with optional prefix stripping, HTTPS + WebSocket reverse proxy (`mod_proxy_http`), per-project auto-start, live console log viewer, and built-in `.venv` + `pip install` manager.
  - Automatic discovery of system Python installations (`py -0p`, `%LOCALAPPDATA%\Programs\Python`, `stacks/python`) and project-local `.venv`.
- **📡 LAN Sharing & Hosts Diagnostics (`src/netinfo.rs`, `src/hostsfile.rs`)**:
  - Automatic LAN IPv4 detection, wildcard `sslip.io` / `nip.io` LAN aliases + SSL SANs, Default LAN IP Host selector (`⭐`), and Windows Firewall helper command.
  - Live detection of unregistered `.test` domains in `C:\Windows\System32\drivers\etc\hosts` with 1-click `.localhost` conversion or Admin PowerShell command copy to prevent `DNS_PROBE_FINISHED_NXDOMAIN`.

### Fixed
- **PHP FastCGI Reliability**:
  - Added `disablereuse=On retry=0 connectiontimeout=10` on Apache `BalancerMember` entries so single-connection Windows `php-cgi.exe` workers never deadlock under keep-alive thread pooling.
  - Increased `php-cgi.exe` startup bind timeout from 8s to 45s using non-intrusive `port_bound_loopback` probing so endpoint antivirus DLL scanning on cold start no longer triggers intermittent timeout errors.

## [0.1.0] - 2026-12-05

Initial public release of **Nivora**, founded and created by [**i7anStudio**](https://github.com/i7anStudio).

### Added
- Native Windows GUI (`egui` / `eframe`) with **DirectX 12 (`wgpu`) + Microsoft WARP software fallback** and OpenGL fallback so Nivora runs even on VMs, RDP, and driverless Windows systems.
- **Multi-version stack management** for Apache, PHP, and MySQL with automatic binary version probing and `.zip` update importing.
- **Per-host PHP version selection** via Apache `mod_proxy_balancer` + `mod_proxy_fcgi` worker pools (compatible with both NTS and TS builds).
- **Virtual Host / Custom Link manager** supporting custom `.test` and zero-admin `.localhost` domains, aliases, custom document roots, starter `index.php` generation, and safe Windows `hosts` file block syncing.
- **Built-in Local Root CA & HTTPS SSL generator** (`rcgen`) with one-click Windows user root trust (`certutil`) and optional HTTP-to-HTTPS redirect per host.
- **Built-in phpMyAdmin integration** (`/phpmyadmin` global alias, auto-generated `config.inc.php`, quick UTF8MB4 database creator dialog, and one-click online downloader/updater).
- **Bilingual interface** (`🇹🇭 ไทย` / `🇬🇧 English`) with instant switching.
- **Process isolation** via Windows Job Objects (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) and Portable Mode (`portable.txt`).
- Packaging scripts (`scripts/package.ps1`), Inno Setup 6 installer script (`installer/nivora.iss`), and GitHub Actions CI/Release workflows.
