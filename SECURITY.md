# Security Policy (นโยบายความปลอดภัย)

## Supported Versions

| Version | Supported          |
| ------- | ------------------ |
| 0.1.x   | :white_check_mark: |

## Scope & Local Development Notice

**Nivora** is designed strictly as a **local development environment** on `127.0.0.1` (and optional trusted LAN testing), similar to MAMP PRO, Laragon, or XAMPP. It is **not** hardened for exposure directly to the public internet:
- PHP `display_errors` is enabled by default for developer convenience.
- The local Root CA private key generated in `%LOCALAPPDATA%\Nivora\certs` is unique to each machine and must never be shared with untrusted parties.

## Reporting a Vulnerability

If you discover a security vulnerability in Nivora itself (for example: command injection in generated configuration files, privilege escalation, or path traversal in archive imports):

1. **Please do NOT open a public GitHub issue** for unpatched security vulnerabilities.
2. Report it privately via [**GitHub Private Vulnerability Reporting**](https://github.com/i7anStudio/nivora/security/advisories/new) on the `i7anStudio/nivora` repository, or contact **[@i7anStudio](https://github.com/i7anStudio)** directly.
3. Include steps to reproduce, affected OS/version, and potential impact. We aim to acknowledge reports within 72 hours.
