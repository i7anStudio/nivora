# Changelog

All notable changes to **Nivora** will be documented in this file.  
Format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
