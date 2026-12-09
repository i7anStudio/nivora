<div align="center">

# ⚡ Nivora

**Modern, Native Local Web Server Manager for Windows — Built in Rust**  
*โปรแกรมจำลอง Web Server สไตล์ MAMP PRO บน Windows พัฒนาด้วยภาษา Rust แท้ น้ำหนักเบา เร็ว และครบเครื่อง*

[![CI](https://github.com/i7anStudio/nivora/actions/workflows/ci.yml/badge.svg)](https://github.com/i7anStudio/nivora/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/i7anStudio/nivora?color=38bdf8&label=Release)](https://github.com/i7anStudio/nivora/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](./LICENSE)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-dea584?logo=rust)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D6?logo=windows)](https://github.com/i7anStudio/nivora/releases)
[![Created by i7anStudio](https://img.shields.io/badge/Created%20by-i7anStudio-8b5cf6?logo=github)](https://github.com/i7anStudio)

**[English](#-english-overview) · [ภาษาไทย](#-ภาพรวมภาษาไทย) · [Downloads](https://github.com/i7anStudio/nivora/releases) · [Contributing](./CONTRIBUTING.md) · [Report Bug](https://github.com/i7anStudio/nivora/issues)**

</div>

---

## 🇹🇭 ภาพรวมภาษาไทย

**Nivora** (ริเริ่มและพัฒนาโดย [**i7anStudio**](https://github.com/i7anStudio)) คือโปรแกรมจัดการเซิร์ฟเวอร์จำลองบนเครื่อง (Local Web Development Environment) สำหรับ Windows ที่ออกแบบมาให้ใช้งานง่ายและทรงพลังระดับ **MAMP PRO** แต่เขียนขึ้นใหม่ทั้งหมดด้วยภาษา **Rust** (Native Desktop GUI ผ่าน `egui` + `wgpu` DirectX 12) จึงเปิดโปรแกรมได้ไว ใช้ทรัพยากรเครื่องน้อย และทำงานได้แม้บนเครื่อง Virtual Machine หรือ Windows Server ที่ไม่มีไดรเวอร์การ์ดจอ

### ✨ จุดเด่นหลัก
- **📦 สลับและอัปเดตเวอร์ชันได้อิสระ (Multi-Version Apache, PHP, MySQL)**
  - รองรับการติดตั้ง Apache, PHP และ MySQL หลายเวอร์ชันในเวลาเดียวกัน
  - เมื่อมีเวอร์ชันใหม่ออกมา แค่กดปุ่ม **"📦 นำเข้าไฟล์อัปเดต (.zip)…"** ในโปรแกรม ระบบจะแตกไฟล์ อ่านเลขเวอร์ชัน และเพิ่มเข้าเมนูให้เลือกใช้งานทันที
  - **แยกเวอร์ชัน PHP รายเว็บไซต์ (Per-Host PHP)** เช่น เว็บ A รัน PHP 8.2 และเว็บ B รัน PHP 8.6 พร้อมกันได้จริงผ่าน FastCGI Balancer Pool (`mod_proxy_fcgi`) รองรับทั้ง PHP แบบ NTS และ TS
  - แยกโฟลเดอร์ฐานข้อมูล MySQL (`datadir`) ตามเวอร์ชันอัตโนมัติ ป้องกันข้อมูลพังเวลาสลับเวอร์ชัน
- **🌐 จัดการลิงก์ / โดเมนองค์กรฟรี (Custom Domains, `.local` mDNS & Virtual Hosts)**
  - สร้าง เปลี่ยนชื่อ หรือเปิด/ปิดโดเมนเองได้ไม่จำกัด เช่น `mywebsite.local`, `myproject.localhost` หรือ `myshop.test`
  - **แชร์ในวง LAN องค์กรแบบฟรี ไม่ใช้ Token และไม่ต้องซื้อโดเมน**: มีระบบ **mDNS (`.local`) Responder (`UDP 224.0.0.251:5353`)** และ **LAN DNS Server (พอร์ต 53)** ในตัว ทำให้เครื่องอื่นในวง LAN (Windows 10/11, macOS, iOS, Android) เปิด `https://mywebsite.local/` ได้ทันทีโดยไม่ต้องจำเลข IP หรือแก้ไฟล์ `hosts`
  - รองรับโดเมนสำรอง (`ServerAlias`) และโฟลเดอร์โปรเจกต์ (`DocumentRoot`) แยกอิสระรายเว็บ พร้อมสร้างหน้าทดสอบเริ่มต้น `index.php` ให้อัตโนมัติ
- **🔒 ทำ HTTPS / SSL ในคลิกเดียว & รองรับวง LAN ครบทุกเว็บ (Built-in Root CA & Multi-Site LAN Portal)**
  - สร้างใบรับรอง **Local Root CA** และออกใบรับรอง SSL (`X.509 SAN` รวมทั้งชื่อโดเมน `.local` และเลข IP วง LAN) ด้วย Rust แท้ (`rcgen`) พร้อมตัวเลือกบังคับ Redirect `HTTP -> HTTPS` ที่รักษาเลข IP/โดเมนเดิมอัตโนมัติ
  - เมื่อเปิดแชร์ผ่านวง LAN (`0.0.0.0`) การเข้าผ่านเลข IP เซิร์ฟเวอร์ (เช่น `http://192.168.x.x/` หรือ `https://192.168.x.x/`) จะแสดงหน้า **Nivora LAN Portal** รวมรายชื่อทุกเว็บไซต์บนเซิร์ฟเวอร์ พร้อมพอร์ตตรงรายโปรเจกต์ (`:8441`, `:8442`) และปุ่มเปิดลิงก์ออนไลน์ผ่าน Cloudflare Quick Tunnel (ไม่ใช้ Token)
- **🐍 รันเว็บโปรเจกต์ Python ได้ในตัว ไม่ต้องเปิด Terminal แยก (Managed Python Web Projects)**
  - รองรับ **FastAPI / Uvicorn, Flask, Django, Streamlit** หรือสคริปต์ `app.py` ทั่วไป โดยรันเบื้องหลังผ่าน Nivora พร้อมระบบ **รันอัตโนมัติ (Auto-start)** และปุ่ม Start / Stop / Restart + ดู Console Log รายโปรเจกต์
  - ผูกเข้ากับระบบจัดการลิงก์และ **HTTPS** ได้ทันที รองรับทั้งการแมปทั้งโดเมน (`https://myproject.local/xxxxx`) หรือแมปเฉพาะพาธย่อย (`/api`, `/xxxxx` ร่วมกับเว็บ PHP เดิม) พร้อมปุ่มสร้าง `.venv` และติดตั้ง `requirements.txt` ในคลิกเดียว
- **🗄 จัดการฐานข้อมูล MySQL ในตัว & phpMyAdmin**
  - แท็บ **จัดการฐานข้อมูล (Databases)** ในตัว: ดูรายชื่อฐานข้อมูล จำนวนตาราง ขนาด (MB), สร้างฐานข้อมูล `utf8mb4` พร้อมกำหนด **ผู้ใช้และรหัสผ่านเฉพาะฐานข้อมูล**, สำรองข้อมูล (**Export `.sql`**), นำเข้า (**Import `.sql`**) และลบฐานข้อมูลได้อย่างปลอดภัย
  - เปิด **phpMyAdmin** ผ่านปุ่มลัดหรือเข้าที่ `http://localhost/phpmyadmin/` พร้อมตั้งค่า Auto-Login ได้ทันที
- **🛡 สะอาด ปลอดภัย และพกพาได้ (Isolated & Portable)**
  - ไม่ดัดแปลงไฟล์ต้นฉบับในโฟลเดอร์ `Apache24`, `php`, `mysql`
  - ควบคุมโปรเซสทั้งหมดด้วย **Windows Job Objects** ปิดโปรแกรมแล้วไม่มีโปรเซสค้างพอร์ต
  - รองรับทั้งโหมดติดตั้งปกติและ **Portable Mode** (เพียงวางไฟล์เปล่า `portable.txt` ข้าง `nivora.exe`)
  - สลับภาษา **🇹🇭 ไทย / 🇬🇧 English** ได้ทันทีจากแถบด้านบน

---

## 🇬🇧 English Overview

**Nivora** (created and maintained by [**i7anStudio**](https://github.com/i7anStudio)) is an open-source, MAMP PRO–inspired local web server manager for Windows written in **Rust**. It orchestrates **Apache**, **multi-version PHP-CGI worker pools**, **MySQL**, **phpMyAdmin**, **custom VirtualHosts**, and a **locally-trusted X.509 Root CA** from a single fast native GUI.

### Key Capabilities
| Feature | Details |
| :--- | :--- |
| **Multi-Version Stacks** | Drop in or import `.zip` archives of any official Windows build of Apache Lounge, PHP (NTS or TS), and MySQL. |
| **Per-Host PHP Versions** | Run PHP 8.2 on `legacy.test` and PHP 8.6 on `app.localhost` simultaneously via `mod_proxy_balancer` + `mod_proxy_fcgi`. |
| **Custom Local Domains** | Full VirtualHost editor with custom hostnames, aliases, per-site document roots, automatic `.localhost` zero-admin routing, and safe Windows `hosts` block syncing. |
| **1-Click Local HTTPS** | Built-in `rcgen` Root CA & per-host SAN leaf certificates trusted in the Windows User Root store (`certutil -user`). |
| **phpMyAdmin Integration** | Auto-configured `/phpmyadmin` alias, 1-click browser launch, quick UTF8MB4 database creator, and built-in online updater. |
| **Universal Windows GUI** | DirectX 12 (`wgpu`) with automatic fallback to Microsoft WARP CPU rasterizer & OpenGL — works on laptops, VMs, RDP, and Windows Server. |

---

## 🏗 สถาปัตยกรรมระบบ (Architecture)

```mermaid
flowchart LR
    UI["Nivora GUI (egui + wgpu DX12/WARP)"] --> SUP["Service Supervisor (Windows Job Objects)"]
    SUP --> AP["Apache httpd.exe (HTTP / HTTPS + SNI)"]
    SUP --> PHP1["PHP Pool A (php-cgi.exe workers)"]
    SUP --> PHP2["PHP Pool B (php-cgi.exe workers)"]
    SUP --> MY["MySQL mysqld.exe (Per-Version datadir)"]
    AP -->|balancer://phpA| PHP1
    AP -->|balancer://phpB| PHP2
    AP -->|Alias /phpmyadmin| PMA["phpMyAdmin"]
    PMA -->|127.0.0.1:port| MY
    SUP --> CA["Local Root CA & SAN Certs (rcgen)"]
    CA -.->|TLS Certs| AP
```

---

## 🚀 การติดตั้งและเริ่มต้นใช้งาน (Quick Start)

1. ดาวน์โหลดไฟล์ติดตั้งจากหน้า [**Releases**](https://github.com/i7anStudio/nivora/releases):
   - **`Nivora-Setup-x.y.z-x64.exe`** — ตัวติดตั้งมาตรฐานแบบ Wizard
   - **`Nivora-Full-x.y.z-x64.zip`** — ชุดพร้อมใช้งานรวม Apache + PHP + MySQL + phpMyAdmin (แตกไฟล์แล้วรัน `Install-Nivora.bat` หรือเปิด `nivora.exe` ได้เลย)
   - **`Nivora-Lite-x.y.z-x64.zip`** — เฉพาะตัวโปรแกรมขนาดเล็ก (~5 MB) สำหรับนำเข้า ZIP ของ Apache/PHP/MySQL เองภายหลัง
2. เปิด **Nivora** แล้วกดปุ่ม **"▶ เริ่มรันเซิร์ฟเวอร์ (Start servers)"**
3. เพิ่มโดเมนเว็บไซต์ของคุณที่แท็บ **"🌐 จัดการลิงก์ / Hosts"** (เช่น `myshop.localhost` หรือ `myshop.test`) และติ๊กเปิด **HTTPS**
4. กด **"🗄 phpMyAdmin"** บนการ์ด MySQL เพื่อสร้างและจัดการฐานข้อมูลได้ทันที!

> **ความต้องการเพิ่มเติมบนเครื่องใหม่:** ติดตั้ง [Microsoft Visual C++ Redistributable (x64)](https://aka.ms/vs/17/release/vc_redist.x64.exe) เพื่อให้ไบนารีของ Apache และ PHP สำหรับ Windows ทำงานได้ครบถ้วน

---

## 🛠 สำหรับนักพัฒนา (Build from Source)

### ความต้องการของระบบ
- Windows 10 / 11 (x64)
- [Rust Toolchain](https://rustup.rs/) (`stable`, Rust 1.81+)
- *(ตัวเลือกเสริม)* [Inno Setup 6](https://jrsoftware.org/isdl.php) สำหรับคอมไพล์ไฟล์ `Nivora-Setup.exe`

### คำสั่งรันและทดสอบ
```powershell
# โคลนโปรเจกต์
git clone https://github.com/i7anStudio/nivora.git
cd nivora

# รันชุดทดสอบ (Unit tests + DX12 WARP test + E2E test)
cargo test

# รันโปรแกรมในโหมด Release
cargo run --release

# สร้างไฟล์แพ็กเกจแจกจ่ายลงในโฟลเดอร์ .\dist\
powershell -ExecutionPolicy Bypass -File .\scripts\package.ps1
```

---

## 🤝 การมีส่วนร่วมพัฒนา (Contributing)

ยินดีต้อนรับนักพัฒนาทุกท่านที่ต้องการร่วมพัฒนาต่อยอด ฟีเจอร์ใหม่ แก้ไขบั๊ก หรือปรับปรุงเอกสาร!  
กรุณาอ่านคู่มือการร่วมพัฒนาได้ที่ [**CONTRIBUTING.md**](./CONTRIBUTING.md) และแนวปฏิบัติของชุมชนที่ [**CODE_OF_CONDUCT.md**](./CODE_OF_CONDUCT.md)

1. กด **Fork** โปรเจกต์จาก `i7anStudio/nivora`
2. สร้างกิ่งงานใหม่ (`git checkout -b feat/your-feature`)
3. ทดสอบโค้ดด้วย `cargo test` และ `cargo clippy`
4. เปิด **Pull Request** กลับมาที่ `main`

---

## 👤 ผู้ริเริ่มโปรเจกต์และการอ้างอิงสิทธิ์ (Author & Attribution)

โปรเจกต์ **Nivora** ก่อตั้ง ออกแบบ และเริ่มต้นพัฒนาโดย **[i7anStudio](https://github.com/i7anStudio)**

- เผยแพร่ภายใต้สัญญาอนุญาต [**MIT License**](./LICENSE) ควบคู่กับประกาศแหล่งที่มาใน [**NOTICE**](./NOTICE)
- อนุญาตให้นำไปใช้งาน ดัดแปลง แจกจ่าย หรือพัฒนาต่อยอดได้ทั้งงานส่วนตัวและงานเชิงพาณิชย์ **โดยต้องคงข้อความลิขสิทธิ์และการอ้างอิงถึงผู้ริเริ่มโปรเจกต์ (`Copyright (c) 2026 i7anStudio — https://github.com/i7anStudio`) ไว้ในไฟล์ `LICENSE`, `NOTICE` และหน้าข้อมูลผู้พัฒนาของโปรแกรมเสมอ**

<div align="center">
  <sub>Crafted with ⚡ and Rust by <a href="https://github.com/i7anStudio"><strong>i7anStudio</strong></a></sub>
</div>
