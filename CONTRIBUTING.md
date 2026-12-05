# 🤝 คู่มือการมีส่วนร่วมพัฒนา (Contributing to Nivora)

ขอบคุณที่สนใจร่วมพัฒนา **Nivora** — โปรเจกต์โอเพนซอร์สที่ริเริ่มโดย [**i7anStudio**](https://github.com/i7anStudio)!  
เอกสารนี้อธิบายขั้นตอนการตั้งค่าสภาพแวดล้อม โครงสร้างโค้ด และแนวทางการส่ง Pull Request เพื่อให้การทำงานร่วมกันเป็นมาตรฐานเดียวกันเหมือนทีมพัฒนาอาชีพ

Thank you for your interest in contributing to **Nivora**, originally created by [**i7anStudio**](https://github.com/i7anStudio)!

---

## 1. การเตรียมเครื่องสำหรับพัฒนา (Development Setup)

1. ติดตั้ง [Rust](https://rustup.rs/) (`rustup`, `cargo`, `rustc` รุ่น `stable` บน Windows x64) และ Visual Studio C++ Build Tools
2. Fork โปรเจกต์ไปยังบัญชี GitHub ของคุณ แล้ว Clone ลงเครื่อง:
   ```powershell
   git clone https://github.com/<your-username>/nivora.git
   cd nivora
   git remote add upstream https://github.com/i7anStudio/nivora.git
   ```
3. *(ตัวเลือกเสริมสำหรับการทดสอบเซิร์ฟเวอร์จริง)* วางชุดไบนารี Windows ของ Apache (`Apache24/`), PHP (`php/`), MySQL (`mysql/`) และ `phpmyadmin/` ไว้ที่รากของโปรเจกต์ หรือในโฟลเดอร์ `stacks/` (โฟลเดอร์เหล่านี้อยู่ใน `.gitignore` แล้ว จะไม่ถูก commit ขึ้น Git)
4. รันโปรแกรม:
   ```powershell
   cargo run
   ```

---

## 2. โครงสร้างโมดูลหลัก (Codebase Overview)

| ไฟล์ | หน้าที่รับผิดชอบ |
| :--- | :--- |
| `src/main.rs` | Entry point, single-instance lock, CLI flags, และชุดทดสอบ E2E |
| `src/ui.rs` | หน้าจอ GUI ทั้งหมด (`eframe`/`egui` + `wgpu` DX12/WARP fallback) รองรับภาษาไทย/อังกฤษ |
| `src/services.rs` | Supervisor thread ดูแลการเปิด/ปิด/รีสตาร์ท และตรวจสอบสถานะ Apache, MySQL, PHP workers |
| `src/stacks.rs` | ค้นหา อ่านเลขเวอร์ชันจากไบนารี และนำเข้าไฟล์ `.zip` ของ Apache / PHP / MySQL |
| `src/apache.rs` | สร้างไฟล์ `httpd.conf` แบบไดนามิก (VirtualHosts, SSL SNI, FastCGI Balancer, `/phpmyadmin`) |
| `src/php.rs` | สร้างไฟล์ `php.ini` แยกตามเวอร์ชัน และจัดการโปรเซส `php-cgi.exe` |
| `src/mysql.rs` | สร้างไฟล์ `my.ini`, แยก `datadir` รายเวอร์ชัน, initialize ครั้งแรก และจัดการรหัสผ่าน `root` |
| `src/phpmyadmin.rs` | ค้นหา ตั้งค่า `config.inc.php` อัตโนมัติ และดาวน์โหลด/อัปเดต phpMyAdmin |
| `src/certs.rs` | สร้าง Local Root CA และออกใบรับรอง SSL รายโดเมนด้วย `rcgen` |
| `src/hostsfile.rs` | จัดการบล็อกโดเมนของ Nivora ในไฟล์ Windows `hosts` |
| `src/process.rs` | ซ่อนหน้าต่าง 콘โซล (`CREATE_NO_WINDOW`) และผูกโปรเซสลูกเข้ากับ Windows Job Objects |
| `src/paths.rs` | จัดการพาธข้อมูลทั้งโหมดติดตั้งปกติ (`%LOCALAPPDATA%\Nivora`) และโหมด Portable |

---

## 3. มาตรฐานโค้ดและการส่ง Pull Request (Workflow & Standards)

1. **การตั้งชื่อกิ่งงาน (Branch Naming)**
   - `feat/<short-name>` — เพิ่มฟีเจอร์ใหม่ (เช่น `feat/nginx-support`)
   - `fix/<short-name>` — แก้ไขบั๊ก (เช่น `fix/port-check`)
   - `docs/<short-name>` — ปรับปรุงเอกสาร
   - `refactor/<short-name>` — ปรับโครงสร้างโค้ดโดยไม่เปลี่ยนพฤติกรรม

2. **การตรวจสอบก่อนส่งโค้ด (Pre-PR Checks)**
   กรุณารันคำสั่งต่อไปนี้ให้ผ่านทั้งหมดโดยไม่มี Warning หรือ Error:
   ```powershell
   cargo fmt --all -- --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```

3. **รูปแบบข้อความ Commit (Conventional Commits)**
   - `feat: add tray icon minimize support`
   - `fix(mysql): handle custom port in health check`
   - `docs: clarify portable mode setup`

4. **การเคารพสิทธิ์ผู้ริเริ่มโปรเจกต์ (Creator Attribution)**
   - ในการส่ง Pull Request หรือการนำโปรเจกต์ไป Fork พัฒนาต่อ กรุณาคงข้อมูลลิขสิทธิ์และเครดิตของผู้ริเริ่มโปรเจกต์ (**`i7anStudio` — <https://github.com/i7anStudio>**) ในไฟล์ `LICENSE`, `NOTICE`, `Cargo.toml`, `build.rs` และส่วน About ของโปรแกรมไว้ครบถ้วน

---

## 4. การรายงานบั๊กและเสนอแนะฟีเจอร์ (Issues & Ideas)

- พบปัญหาการใช้งาน: เปิด Issue ด้วยแม่แบบ **Bug Report** พร้อมแนบล็อกจากแท็บ *📄 ล็อก (Logs)* และระบุรุ่นของ Windows / Apache / PHP / MySQL
- เสนอไอเดียใหม่: เปิด Issue ด้วยแม่แบบ **Feature Request** อธิบายรูปแบบการใช้งานที่ต้องการ
