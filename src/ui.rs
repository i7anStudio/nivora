//! The desktop user interface (egui / eframe), supporting Thai & English.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};

use crate::config::{valid_hostname, Host, Lang, Settings};
use crate::process::{edit_file, hidden, open_path, tail_file};
use crate::services::{self, Cmd, PoolInfo, Shared, SharedRef, State};
use crate::stacks::{self, Inventory, Kind, Stack};
use crate::{apache, certs, icon, mysql, paths, php, phpmyadmin, sites};

const GREEN: Color32 = Color32::from_rgb(74, 222, 128);
const YELLOW: Color32 = Color32::from_rgb(250, 204, 21);
const RED: Color32 = Color32::from_rgb(248, 113, 113);
const GRAY: Color32 = Color32::from_rgb(120, 120, 130);
const ACCENT: Color32 = Color32::from_rgb(56, 189, 248);

pub fn run() -> eframe::Result<()> {
    let force_glow = std::env::args().any(|a| a == "--glow");
    let make_viewport = || {
        egui::ViewportBuilder::default()
            .with_title("Nivora — Local Server Manager")
            .with_inner_size([1100.0, 740.0])
            .with_min_inner_size([860.0, 580.0])
            .with_icon(Arc::new(icon::app_icon()))
    };

    if !force_glow {
        let wgpu_opts = eframe::NativeOptions {
            viewport: make_viewport(),
            renderer: eframe::Renderer::Wgpu,
            wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
                wgpu_setup: eframe::egui_wgpu::WgpuSetup::CreateNew(build_wgpu_setup()),
                ..Default::default()
            },
            ..Default::default()
        };
        match eframe::run_native("Nivora", wgpu_opts, Box::new(|cc| Ok(Box::new(App::new(cc))))) {
            Ok(()) => return Ok(()),
            Err(e) => {
                eprintln!("wgpu renderer failed ({e}), falling back to OpenGL (glow)...");
            }
        }
    }

    let glow_opts = eframe::NativeOptions {
        viewport: make_viewport(),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native("Nivora", glow_opts, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

/// Configures wgpu with DirectX 12 + Vulkan + OpenGL and automatic fallback to
/// Windows's built-in Microsoft Basic Render Driver (WARP CPU rasterizer), so Nivora
/// runs on PCs without GPU drivers, Virtual Machines, Windows Server, and Remote Desktop.
fn build_wgpu_setup() -> eframe::egui_wgpu::WgpuSetupCreateNew {
    use eframe::wgpu;
    let mut setup = eframe::egui_wgpu::WgpuSetupCreateNew::default();
    setup.instance_descriptor.backends = wgpu::Backends::from_env()
        .unwrap_or(wgpu::Backends::DX12 | wgpu::Backends::VULKAN | wgpu::Backends::GL);
    setup.power_preference = wgpu::PowerPreference::LowPower;
    setup.native_adapter_selector = Some(Arc::new(|adapters, surface| {
        let mut candidates: Vec<&wgpu::Adapter> = adapters
            .iter()
            .filter(|a| surface.is_none_or(|s| a.is_surface_supported(s)))
            .collect();
        if candidates.is_empty() {
            candidates = adapters.iter().collect();
        }
        candidates.sort_by_key(|a| {
            let info = a.get_info();
            let backend_rank = match info.backend {
                wgpu::Backend::Dx12 => 0,
                wgpu::Backend::Vulkan => 1,
                _ => 2,
            };
            let type_rank = match info.device_type {
                wgpu::DeviceType::IntegratedGpu => 0,
                wgpu::DeviceType::DiscreteGpu => 1,
                wgpu::DeviceType::VirtualGpu => 2,
                wgpu::DeviceType::Other => 3,
                wgpu::DeviceType::Cpu => 4,
            };
            (type_rank, backend_rank)
        });
        candidates
            .first()
            .map(|a| (*a).clone())
            .ok_or_else(|| "No compatible DirectX/Vulkan/WARP graphics adapter found.".to_string())
    }));
    setup.device_descriptor = Arc::new(|adapter| {
        let limits = wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits());
        wgpu::DeviceDescriptor {
            label: Some("nivora wgpu device"),
            required_features: wgpu::Features::default(),
            required_limits: limits,
            memory_hints: wgpu::MemoryHints::MemoryUsage,
        }
    });
    setup
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Dashboard,
    Hosts,
    Versions,
    Settings,
    Logs,
}

struct HostDraft {
    index: Option<usize>,
    host: Host,
    aliases: String,
    error: String,
}

#[derive(Clone, Default)]
struct Snap {
    apache: State,
    mysql: State,
    apache_version: Option<String>,
    mysql_version: Option<String>,
    pools: Vec<PoolInfo>,
    busy: bool,
}

pub struct App {
    settings: Settings,
    draft: Settings,
    inv: Inventory,
    scan_rx: Option<Receiver<Inventory>>,
    import_rx: Option<Receiver<anyhow::Result<Stack>>>,
    pma_rx: Option<Receiver<anyhow::Result<(PathBuf, String)>>>,
    pma_info: Option<(PathBuf, String)>,
    create_db_open: bool,
    new_db_name: String,
    first_scan: bool,
    shared: SharedRef,
    tx: Sender<Cmd>,
    snap: Snap,
    tab: Tab,
    host_draft: Option<HostDraft>,
    confirm_delete: Option<usize>,
    log_choice: usize,
    log_text: String,
    log_read: Option<Instant>,
    pw_new: String,
    pw_show: bool,
    ca_trusted: Option<bool>,
    notice: Option<(String, bool)>,
    show_activity: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_style(&cc.egui_ctx);
        let settings = Settings::load();
        let shared: SharedRef = Arc::new(Mutex::new(Shared::default()));
        let tx = services::spawn(
            shared.clone(),
            cc.egui_ctx.clone(),
            settings.clone(),
            Inventory::default(),
        );
        services::log(
            &shared,
            format!(
                "Nivora {} - data folder: {}",
                env!("CARGO_PKG_VERSION"),
                paths::data_dir().display()
            ),
        );

        if let Some(h) = settings.hosts.iter().find(|h| h.name == "localhost") {
            let _ = sites::create_site_folder(&h.docroot, &h.name);
        }

        let mut app = App {
            draft: settings.clone(),
            settings,
            inv: Inventory::default(),
            scan_rx: None,
            import_rx: None,
            pma_rx: None,
            pma_info: phpmyadmin::find_dir().map(|d| {
                let v = phpmyadmin::read_version(&d).unwrap_or_else(|| "installed".into());
                (d, v)
            }),
            create_db_open: false,
            new_db_name: String::new(),
            first_scan: true,
            shared,
            tx,
            snap: Snap::default(),
            tab: Tab::Dashboard,
            host_draft: None,
            confirm_delete: None,
            log_choice: 0,
            log_text: String::new(),
            log_read: None,
            pw_new: String::new(),
            pw_show: false,
            ca_trusted: None,
            notice: None,
            show_activity: true,
        };
        app.rescan(&cc.egui_ctx);
        app
    }

    fn tr<'a>(&self, th: &'a str, en: &'a str) -> &'a str {
        match self.settings.lang {
            Lang::Th => th,
            Lang::En => en,
        }
    }

    // ------------------------------------------------------------ helpers

    fn rescan(&mut self, ctx: &egui::Context) {
        if self.scan_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let extra = self.settings.extra_stack_paths.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let inv = stacks::scan(&extra);
            let _ = tx.send(inv);
            ctx.request_repaint();
        });
        self.scan_rx = Some(rx);
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.pma_rx {
            if let Ok(res) = rx.try_recv() {
                self.pma_rx = None;
                match res {
                    Ok((dir, ver)) => {
                        let _ = phpmyadmin::configure(&dir, &self.settings);
                        self.pma_info = Some((dir.clone(), ver.clone()));
                        let msg = format!(
                            "{} phpMyAdmin {} ({})",
                            self.tr("ติดตั้ง/อัปเดตสำเร็จ:", "Installed/updated:"),
                            ver,
                            dir.display()
                        );
                        services::log(&self.shared, &msg);
                        self.notice = Some((msg, false));
                        self.restart_apache_if_running();
                    }
                    Err(e) => {
                        let msg = format!("{e:#}");
                        services::log(&self.shared, format!("ERROR installing phpMyAdmin: {msg}"));
                        self.notice = Some((msg, true));
                    }
                }
            }
        }

        if let Some(rx) = &self.import_rx {
            if let Ok(res) = rx.try_recv() {
                self.import_rx = None;
                match res {
                    Ok(st) => {
                        let msg = format!(
                            "{} {} {} ({})",
                            self.tr("นำเข้าเรียบร้อย:", "Imported:"),
                            st.kind.label(),
                            st.version,
                            st.path.display()
                        );
                        services::log(&self.shared, &msg);
                        self.notice = Some((msg, false));
                        self.rescan(ctx);
                    }
                    Err(e) => {
                        let msg = format!("{e:#}");
                        services::log(&self.shared, format!("ERROR importing archive: {msg}"));
                        self.notice = Some((msg, true));
                    }
                }
            }
        }

        let Some(rx) = &self.scan_rx else { return };
        let Ok(inv) = rx.try_recv() else { return };
        self.scan_rx = None;
        self.inv = inv;

        let s = &mut self.settings;
        for (kind, sel) in [
            (Kind::Apache, &mut s.apache_version),
            (Kind::Mysql, &mut s.mysql_version),
            (Kind::Php, &mut s.default_php),
        ] {
            if self.inv.find(kind, sel).is_none() {
                if let Some(first) = self.inv.list(kind).first() {
                    *sel = first.version.clone();
                }
            }
        }
        self.draft.apache_version = self.settings.apache_version.clone();
        self.draft.mysql_version = self.settings.mysql_version.clone();
        self.draft.default_php = self.settings.default_php.clone();
        self.pma_info = phpmyadmin::find_dir().map(|d| {
            let v = phpmyadmin::read_version(&d).unwrap_or_else(|| "installed".into());
            (d, v)
        });
        services::log(
            &self.shared,
            format!(
                "Found: Apache [{}]  PHP [{}]  MySQL [{}]",
                versions(&self.inv.apache),
                versions(&self.inv.php),
                versions(&self.inv.mysql)
            ),
        );
        self.persist();
        if self.first_scan {
            self.first_scan = false;
            if self.settings.start_on_launch {
                let _ = self.tx.send(Cmd::StartAll);
            }
        }
    }

    fn start_zip_import(&mut self, zip_path: PathBuf, ctx: &egui::Context) {
        if self.import_rx.is_some() {
            return;
        }
        services::log(&self.shared, format!("Importing {} ...", zip_path.display()));
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = stacks::import_zip(&zip_path);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        self.import_rx = Some(rx);
    }

    fn start_pma_download(&mut self, ctx: &egui::Context) {
        if self.pma_rx.is_some() {
            return;
        }
        services::log(&self.shared, "Downloading latest official phpMyAdmin ...");
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = phpmyadmin::download_and_install();
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        self.pma_rx = Some(rx);
    }

    fn start_pma_zip_import(&mut self, zip_path: PathBuf, ctx: &egui::Context) {
        if self.pma_rx.is_some() {
            return;
        }
        services::log(
            &self.shared,
            format!("Importing phpMyAdmin from {} ...", zip_path.display()),
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = phpmyadmin::install_from_zip(&zip_path);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
        self.pma_rx = Some(rx);
    }

    fn open_phpmyadmin(&mut self, ctx: &egui::Context) {
        if self.pma_info.is_none() {
            self.notice = Some((
                self.tr(
                    "กำลังดาวน์โหลดและติดตั้ง phpMyAdmin ให้อัตโนมัติ กรุณารอสักครู่…",
                    "Downloading and installing phpMyAdmin automatically…",
                )
                .into(),
                false,
            ));
            self.start_pma_download(ctx);
            return;
        }
        if !self.snap.apache.is_running() || !self.snap.mysql.is_running() {
            self.notice = Some((
                self.tr(
                    "กรุณากด '▶ เริ่มรันเซิร์ฟเวอร์' ให้ทั้ง Apache และ MySQL ทำงานก่อนเปิด phpMyAdmin",
                    "Please start both Apache and MySQL first before opening phpMyAdmin.",
                )
                .into(),
                true,
            ));
            return;
        }
        open_path(phpmyadmin::url(&self.settings));
    }

    fn persist(&mut self) {
        if let Err(e) = self.settings.save() {
            self.notice = Some((format!("Could not save settings: {e}"), true));
        }
        let _ = self.tx.send(Cmd::Update(
            Box::new(self.settings.clone()),
            Box::new(self.inv.clone()),
        ));
    }

    fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    fn restart_apache_if_running(&self) {
        if self.snap.apache.is_running() {
            self.send(Cmd::RestartApache);
        }
    }

    fn take_snapshot(&mut self) {
        let s = self.shared.lock().unwrap();
        self.snap = Snap {
            apache: s.apache.clone(),
            mysql: s.mysql.clone(),
            apache_version: s.apache_version.clone(),
            mysql_version: s.mysql_version.clone(),
            pools: s.pools.clone(),
            busy: s.busy,
        };
    }

    fn any_running(&self) -> bool {
        self.snap.apache.is_active() || self.snap.mysql.is_active()
    }

    // ------------------------------------------------------------ top bar

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        ui.horizontal(|ui| {
            ui.label(RichText::new("⚡ Nivora").size(22.0).strong().color(ACCENT));
            ui.add_space(14.0);
            let tabs = match lang {
                Lang::Th => [
                    (Tab::Dashboard, "🏠 แดชบอร์ด"),
                    (Tab::Hosts, "🌐 จัดการลิงก์ / Hosts"),
                    (Tab::Versions, "📦 เวอร์ชันโปรแกรม"),
                    (Tab::Settings, "⚙ ตั้งค่า & HTTPS"),
                    (Tab::Logs, "📄 ล็อก"),
                ],
                Lang::En => [
                    (Tab::Dashboard, "🏠 Dashboard"),
                    (Tab::Hosts, "🌐 Hosts / Links"),
                    (Tab::Versions, "📦 Versions"),
                    (Tab::Settings, "⚙ Settings & HTTPS"),
                    (Tab::Logs, "📄 Logs"),
                ],
            };
            for (tab, label) in tabs {
                ui.selectable_value(&mut self.tab, tab, RichText::new(label).size(15.0));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let running = self.any_running();
                let (label, color) = if running {
                    (self.tr("■  หยุดเซิร์ฟเวอร์", "■  Stop servers"), RED)
                } else {
                    (self.tr("▶  เริ่มรันเซิร์ฟเวอร์", "▶  Start servers"), GREEN)
                };
                let btn = egui::Button::new(RichText::new(label).size(15.5).strong().color(Color32::BLACK))
                    .fill(color)
                    .min_size(egui::vec2(158.0, 34.0));
                if ui.add_enabled(!self.snap.busy, btn).clicked() {
                    self.send(if running { Cmd::StopAll } else { Cmd::StartAll });
                }

                let lang_label = match self.settings.lang {
                    Lang::Th => "🇹🇭 ไทย",
                    Lang::En => "🇬🇧 EN",
                };
                if ui
                    .button(lang_label)
                    .on_hover_text("Switch language / เปลี่ยนภาษา (ไทย / English)")
                    .clicked()
                {
                    self.settings.lang = match self.settings.lang {
                        Lang::Th => Lang::En,
                        Lang::En => Lang::Th,
                    };
                    self.draft.lang = self.settings.lang;
                    self.persist();
                }

                if self.snap.busy
                    || self.scan_rx.is_some()
                    || self.import_rx.is_some()
                    || self.pma_rx.is_some()
                {
                    ui.add(egui::Spinner::new());
                }
            });
        });
    }

    // ------------------------------------------------------------ dashboard

    fn dashboard(&mut self, ui: &mut egui::Ui) {
        if self.inv.is_empty() && self.scan_rx.is_none() {
            ui.colored_label(
                RED,
                format!(
                    "{} {}\\apache|php|mysql",
                    self.tr(
                        "ยังไม่พบ Apache / PHP / MySQL กรุณานำเข้าหรือวางโฟลเดอร์ไว้ใน",
                        "No server versions found. Import a ZIP on the Versions tab or place Apache / PHP / MySQL in",
                    ),
                    paths::primary_stacks_dir().display()
                ),
            );
            ui.add_space(8.0);
        }
        let lang = self.settings.lang;
        ui.columns(3, |cols| {
            // Apache
            let ap = self.snap.apache.clone();
            card(&mut cols[0], "Apache", &ap, lang, |ui| {
                kv(
                    ui,
                    if lang == Lang::Th {
                        "เวอร์ชัน"
                    } else {
                        "Version"
                    },
                    self.snap
                        .apache_version
                        .clone()
                        .unwrap_or_else(|| self.settings.apache_version.clone()),
                );
                kv(ui, "HTTP port", self.settings.http_port.to_string());
                if self.settings.any_ssl() {
                    kv(ui, "HTTPS port", self.settings.https_port.to_string());
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!ap.is_active(), egui::Button::new("Start"))
                        .clicked()
                    {
                        self.send(Cmd::StartApache);
                    }
                    if ui
                        .add_enabled(ap.is_active(), egui::Button::new("Stop"))
                        .clicked()
                    {
                        self.send(Cmd::StopApache);
                    }
                    if ui
                        .add_enabled(ap.is_running(), egui::Button::new("Restart"))
                        .clicked()
                    {
                        self.send(Cmd::RestartApache);
                    }
                });
            });
            // MySQL
            let my = self.snap.mysql.clone();
            card(&mut cols[1], "MySQL", &my, lang, |ui| {
                kv(
                    ui,
                    if lang == Lang::Th {
                        "เวอร์ชัน"
                    } else {
                        "Version"
                    },
                    self.snap
                        .mysql_version
                        .clone()
                        .unwrap_or_else(|| self.settings.mysql_version.clone()),
                );
                kv(ui, "Port", self.settings.mysql_port.to_string());
                kv(
                    ui,
                    "User / password",
                    format!(
                        "root / {}",
                        mask(&self.settings.mysql_root_password, self.pw_show)
                    ),
                );
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!my.is_active(), egui::Button::new("Start"))
                        .clicked()
                    {
                        self.send(Cmd::StartMysql);
                    }
                    if ui
                        .add_enabled(my.is_active(), egui::Button::new("Stop"))
                        .clicked()
                    {
                        self.send(Cmd::StopMysql);
                    }
                    let pma_ready = ap.is_running() && my.is_running();
                    if ui
                        .add_enabled(
                            pma_ready || self.pma_info.is_none(),
                            egui::Button::new(RichText::new("🗄 phpMyAdmin").strong().color(ACCENT)),
                        )
                        .on_hover_text(phpmyadmin::url(&self.settings))
                        .clicked()
                    {
                        let ctx = ui.ctx().clone();
                        self.open_phpmyadmin(&ctx);
                    }
                    if ui
                        .add_enabled(
                            my.is_running(),
                            egui::Button::new(if lang == Lang::Th {
                                "➕ สร้าง DB"
                            } else {
                                "➕ New DB"
                            }),
                        )
                        .on_hover_text(if lang == Lang::Th {
                            "สร้างฐานข้อมูลใหม่แบบด่วน (utf8mb4)"
                        } else {
                            "Quickly create a new UTF8MB4 database"
                        })
                        .clicked()
                    {
                        self.create_db_open = true;
                    }
                    if ui
                        .add_enabled(my.is_running(), egui::Button::new("CLI"))
                        .on_hover_text(if lang == Lang::Th {
                            "เปิดหน้าต่างคำสั่ง MySQL"
                        } else {
                            "Open a MySQL command-line client"
                        })
                        .clicked()
                    {
                        self.open_mysql_shell();
                    }
                });
            });
            // PHP
            let php_state = if self.snap.pools.is_empty() {
                State::Stopped
            } else if self.snap.pools.iter().all(|p| p.alive == p.ports.len()) {
                State::Running
            } else {
                State::Starting
            };
            card(&mut cols[2], "PHP (FastCGI)", &php_state, lang, |ui| {
                kv(
                    ui,
                    if lang == Lang::Th {
                        "ค่าเริ่มต้น"
                    } else {
                        "Default"
                    },
                    self.settings.default_php.clone(),
                );
                if self.snap.pools.is_empty() {
                    ui.label(
                        RichText::new(if lang == Lang::Th {
                            "เริ่มทำงานอัตโนมัติพร้อมกับ Apache"
                        } else {
                            "Starts automatically together with Apache"
                        })
                        .weak(),
                    );
                }
                for p in &self.snap.pools {
                    kv(
                        ui,
                        &format!("PHP {}", p.version),
                        format!("{}/{} workers", p.alive, p.ports.len()),
                    );
                }
            });
        });

        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.heading(self.tr(
                "เว็บไซต์และลิงก์ของคุณ (Virtual Hosts)",
                "Your sites & links (Virtual Hosts)",
            ));
            if ui.button(self.tr("➕ เพิ่มลิงก์ใหม่", "➕ Add host")).clicked()
            {
                self.tab = Tab::Hosts;
                self.new_host_draft();
            }
        });
        ui.separator();
        let running = self.snap.apache.is_running();
        egui::ScrollArea::vertical()
            .id_salt("dash_sites")
            .max_height(260.0)
            .show(ui, |ui| {
                egui::Grid::new("dash_hosts")
                    .num_columns(4)
                    .striped(true)
                    .spacing([18.0, 8.0])
                    .show(ui, |ui| {
                        for h in self.settings.hosts.iter().filter(|h| h.enabled) {
                            ui.label(RichText::new(&h.name).strong());
                            let php = if h.php.is_empty() {
                                format!("PHP {} (default)", self.settings.default_php)
                            } else {
                                format!("PHP {}", h.php)
                            };
                            ui.label(php);
                            ui.horizontal(|ui| {
                                let url = h.url(false, self.settings.http_port, self.settings.https_port);
                                if ui
                                    .add_enabled(running, egui::Button::new("🌐 HTTP"))
                                    .on_hover_text(&url)
                                    .clicked()
                                {
                                    open_path(&url);
                                }
                                if h.ssl {
                                    let url = h.url(true, self.settings.http_port, self.settings.https_port);
                                    if ui
                                        .add_enabled(running, egui::Button::new("🔒 HTTPS"))
                                        .on_hover_text(&url)
                                        .clicked()
                                    {
                                        open_path(&url);
                                    }
                                }
                            });
                            if ui
                                .link(h.docroot.display().to_string())
                                .on_hover_text(self.tr("เปิดโฟลเดอร์โปรเจกต์", "Open project folder"))
                                .clicked()
                            {
                                open_path(&h.docroot);
                            }
                            ui.end_row();
                        }
                    });
            });

        ui.add_space(14.0);
        ui.heading(self.tr("ทางลัดด่วน", "Quick actions"));
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(RichText::new(self.tr("🗄 เปิด phpMyAdmin จัดการฐานข้อมูล", "🗄 Open phpMyAdmin")).strong())
                .on_hover_text(phpmyadmin::url(&self.settings))
                .clicked()
            {
                let ctx = ui.ctx().clone();
                self.open_phpmyadmin(&ctx);
            }
            if ui
                .button(self.tr("📁 โฟลเดอร์เก็บเว็บ (htdocs)", "📁 Sites folder"))
                .clicked()
            {
                let _ = std::fs::create_dir_all(&self.settings.sites_root);
                open_path(&self.settings.sites_root);
            }
            if ui
                .button(self.tr("📁 โฟลเดอร์ข้อมูล Nivora", "📁 Data folder"))
                .clicked()
            {
                open_path(paths::data_dir());
            }
            if ui.button("📝 Apache custom.conf").clicked() {
                let p = apache::custom_conf_path();
                if !p.exists() {
                    let _ = std::fs::create_dir_all(p.parent().unwrap());
                    let _ = std::fs::write(
                        &p,
                        "# Your own Apache directives. Included at the end of the generated httpd.conf.\r\n",
                    );
                }
                edit_file(&p);
            }
            if let Some(st) = self.inv.pick(Kind::Php, &self.settings.default_php).cloned() {
                if ui.button(format!("📝 php.ini ({})", st.version)).clicked() {
                    match php::ensure_ini(&st, &self.settings) {
                        Ok(p) => edit_file(&p),
                        Err(e) => self.notice = Some((e.to_string(), true)),
                    }
                }
            }
            if ui
                .button(self.tr("🔒 เชื่อถือใบรับรอง HTTPS", "🔒 Trust HTTPS CA"))
                .clicked()
            {
                match certs::trust_ca() {
                    Ok(_) => {
                        self.ca_trusted = None;
                        self.notice = Some((
                            self.tr(
                                "ติดตั้งใบรับรอง Root CA ใน Windows เรียบร้อยแล้ว! เปิดลิงก์ https:// ได้เลย",
                                "Root CA trusted in Windows! Browsers will now accept your https:// sites.",
                            )
                            .into(),
                            false,
                        ));
                    }
                    Err(e) => self.notice = Some((format!("{e:#}"), true)),
                }
            }
            if ui.button(self.tr("🔄 รีสตาร์ททั้งหมด", "🔄 Restart all")).clicked()
            {
                self.send(Cmd::RestartAll);
            }
        });

        for (name, st) in [("Apache", &self.snap.apache), ("MySQL", &self.snap.mysql)] {
            if let State::Error(e) = st {
                ui.add_space(10.0);
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.colored_label(RED, RichText::new(format!("{name} error")).strong());
                    egui::ScrollArea::vertical()
                        .id_salt(name)
                        .max_height(140.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new(e).monospace().size(12.0));
                        });
                });
            }
        }
    }

    fn open_mysql_shell(&self) {
        use std::os::windows::process::CommandExt;
        let Some(st) = self.inv.pick(Kind::Mysql, &self.settings.mysql_version) else {
            return;
        };
        let _ = std::process::Command::new(st.mysql_client())
            .args(["--no-defaults", "--protocol=TCP", "-h", "127.0.0.1", "-u", "root"])
            .arg(format!("--port={}", self.settings.mysql_port))
            .arg(format!("--password={}", self.settings.mysql_root_password))
            .creation_flags(0x0000_0010) // CREATE_NEW_CONSOLE
            .spawn();
    }

    // ------------------------------------------------------------ hosts

    fn new_host_draft(&mut self) {
        self.host_draft = Some(HostDraft {
            index: None,
            host: Host {
                name: String::new(),
                ssl: true,
                ..Default::default()
            },
            aliases: String::new(),
            error: String::new(),
        });
    }

    fn hosts_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading(self.tr("จัดการลิงก์ / โดเมนจำลอง (Hosts)", "Hosts / Custom Links"));
            ui.label(
                RichText::new(self.tr(
                    "สร้าง เปลี่ยนชื่อลิงก์ กำหนดโฟลเดอร์ เลือก PHP แยกรายเว็บ และเปิดใช้ HTTPS ได้อิสระ",
                    "Create or rename custom local domains, choose folder & PHP version per site, and toggle HTTPS.",
                ))
                .weak(),
            );
        });
        ui.horizontal(|ui| {
            if ui.button(self.tr("➕ เพิ่มลิงก์ใหม่", "➕ Add host")).clicked() {
                self.new_host_draft();
            }
            if ui
                .button(self.tr("📝 อัปเดตไฟล์ Windows hosts ทันที", "📝 Sync Windows hosts file"))
                .on_hover_text(self.tr(
                    "เขียนชื่อลิงก์ทั้งหมดลงใน C:\\Windows\\System32\\drivers\\etc\\hosts (ขอสิทธิ์ Admin อัตโนมัติ)",
                    "Write all host names into Windows hosts file (prompts for UAC admin permission if needed)",
                ))
                .clicked()
            {
                self.send(Cmd::SyncHosts);
            }
        });
        ui.separator();

        let lang = self.settings.lang;
        let mut changed = false;
        let mut edit: Option<usize> = None;
        egui::ScrollArea::vertical().id_salt("hosts_list").show(ui, |ui| {
            egui::Grid::new("hosts_grid")
                .num_columns(6)
                .striped(true)
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(if lang == Lang::Th {
                            "เปิดใช้"
                        } else {
                            "On"
                        })
                        .strong(),
                    );
                    ui.label(
                        RichText::new(if lang == Lang::Th {
                            "ชื่อลิงก์ / โดเมน"
                        } else {
                            "Domain / Link"
                        })
                        .strong(),
                    );
                    ui.label(RichText::new("PHP").strong());
                    ui.label(RichText::new("HTTPS").strong());
                    ui.label(
                        RichText::new(if lang == Lang::Th {
                            "โฟลเดอร์เว็บ (Document Root)"
                        } else {
                            "Document root"
                        })
                        .strong(),
                    );
                    ui.label("");
                    ui.end_row();
                    let n = self.settings.hosts.len();
                    for i in 0..n {
                        let h = &mut self.settings.hosts[i];
                        if ui.checkbox(&mut h.enabled, "").changed() {
                            changed = true;
                        }
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&h.name).strong());
                            if !h.aliases.is_empty() {
                                ui.label(RichText::new(h.aliases.join(", ")).weak().size(12.0));
                            }
                        });
                        ui.label(if h.php.is_empty() {
                            "default".to_string()
                        } else {
                            h.php.clone()
                        });
                        if ui.checkbox(&mut h.ssl, "").changed() {
                            changed = true;
                        }
                        if ui.link(h.docroot.display().to_string()).clicked() {
                            open_path(&h.docroot);
                        }
                        ui.horizontal(|ui| {
                            if ui
                                .button(if lang == Lang::Th {
                                    "✏ แก้ไข / เปลี่ยนชื่อ"
                                } else {
                                    "✏ Edit / Rename"
                                })
                                .clicked()
                            {
                                edit = Some(i);
                            }
                            let prefer_https = self.settings.hosts[i].ssl;
                            let url = self.settings.hosts[i].url(
                                prefer_https,
                                self.settings.http_port,
                                self.settings.https_port,
                            );
                            if ui.button("🌐").on_hover_text(&url).clicked() {
                                open_path(&url);
                            }
                            let docroot = self.settings.hosts[i].docroot.clone();
                            if ui
                                .button("💻")
                                .on_hover_text(if lang == Lang::Th {
                                    "เปิดใน VS Code"
                                } else {
                                    "Open in VS Code"
                                })
                                .clicked()
                            {
                                if hidden("code.cmd").arg(&docroot).spawn().is_err() {
                                    open_path(&docroot);
                                }
                            }
                            if self.settings.hosts[i].name != "localhost"
                                && ui
                                    .button("🗑")
                                    .on_hover_text(if lang == Lang::Th {
                                        "ลบลิงก์ (ไม่ลบไฟล์โปรเจกต์)"
                                    } else {
                                        "Remove host (files are kept)"
                                    })
                                    .clicked()
                            {
                                self.confirm_delete = Some(i);
                            }
                        });
                        ui.end_row();
                    }
                });
        });
        if let Some(i) = edit {
            let h = self.settings.hosts[i].clone();
            self.host_draft = Some(HostDraft {
                index: Some(i),
                aliases: h.aliases.join(", "),
                host: h,
                error: String::new(),
            });
        }
        if changed {
            self.persist();
            self.restart_apache_if_running();
        }
    }

    fn host_editor(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.host_draft.take() else {
            return;
        };
        let mut keep = true;
        let mut save = false;
        let is_localhost = d.index.is_some()
            && self
                .settings
                .hosts
                .get(d.index.unwrap())
                .map(|h| h.name == "localhost")
                .unwrap_or(false);
        let title = if d.index.is_some() {
            self.tr("แก้ไขลิงก์ / เปลี่ยนชื่อโดเมน", "Edit / Rename Host")
        } else {
            self.tr("เพิ่มลิงก์ใหม่ (New Host)", "New Host")
        };
        let lang = self.settings.lang;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                egui::Grid::new("host_edit").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
                    ui.label(if lang == Lang::Th { "ชื่อลิงก์ (Domain)" } else { "Host name" });
                    let prev_name = d.host.name.clone();
                    ui.vertical(|ui| {
                        ui.add_enabled(
                            !is_localhost,
                            egui::TextEdit::singleline(&mut d.host.name)
                                .hint_text("myproject.test หรือ myproject.localhost")
                                .desired_width(330.0),
                        );
                        ui.label(
                            RichText::new(if lang == Lang::Th {
                                "💡 ใช้ .localhost (เช่น shop.localhost) ได้ทันทีโดยไม่ต้องใช้สิทธิ์ Admin แก้ไฟล์ hosts"
                            } else {
                                "💡 Tip: .localhost names (e.g. shop.localhost) work without editing hosts or UAC"
                            })
                            .weak()
                            .size(11.5),
                        );
                    });
                    // Auto-fill docroot for brand new host while typing if empty or matching previous auto path
                    if d.index.is_none() {
                        let prev_auto = self.settings.sites_root.join(prev_name.trim());
                        if d.host.docroot.as_os_str().is_empty() || d.host.docroot == prev_auto {
                            let trimmed = d.host.name.trim();
                            if !trimmed.is_empty() {
                                d.host.docroot = self.settings.sites_root.join(trimmed);
                            }
                        }
                    }
                    ui.end_row();

                    ui.label(if lang == Lang::Th { "ลิงก์สำรอง (Aliases)" } else { "Aliases" });
                    ui.add(
                        egui::TextEdit::singleline(&mut d.aliases)
                            .hint_text("www.myproject.test, api.myproject.test")
                            .desired_width(330.0),
                    );
                    ui.end_row();

                    ui.label(if lang == Lang::Th { "โฟลเดอร์โปรเจกต์" } else { "Document root" });
                    ui.horizontal(|ui| {
                        let mut s = d.host.docroot.display().to_string();
                        if ui.add(egui::TextEdit::singleline(&mut s).desired_width(240.0)).changed() {
                            d.host.docroot = PathBuf::from(s);
                        }
                        if ui.button(if lang == Lang::Th { "เลือก…" } else { "Browse…" }).clicked() {
                            let mut dlg = rfd::FileDialog::new();
                            if self.settings.sites_root.exists() {
                                dlg = dlg.set_directory(&self.settings.sites_root);
                            }
                            if let Some(p) = dlg.pick_folder() {
                                d.host.docroot = p;
                            }
                        }
                    });
                    ui.end_row();

                    ui.label("");
                    if ui
                        .small_button(if lang == Lang::Th {
                            "ตั้งโฟลเดอร์เป็น htdocs\\<ชื่อลิงก์>"
                        } else {
                            "Use sites folder\\<host name>"
                        })
                        .clicked()
                        && !d.host.name.trim().is_empty()
                    {
                        d.host.docroot = self.settings.sites_root.join(d.host.name.trim());
                    }
                    ui.end_row();

                    ui.label(if lang == Lang::Th { "เวอร์ชัน PHP" } else { "PHP version" });
                    let sel = if d.host.php.is_empty() {
                        format!("Default ({})", self.settings.default_php)
                    } else {
                        d.host.php.clone()
                    };
                    egui::ComboBox::from_id_salt("host_php").selected_text(sel).show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut d.host.php,
                            String::new(),
                            format!("Default ({})", self.settings.default_php),
                        );
                        for s in &self.inv.php {
                            ui.selectable_value(&mut d.host.php, s.version.clone(), &s.version);
                        }
                    });
                    ui.end_row();

                    ui.label("HTTPS");
                    ui.checkbox(
                        &mut d.host.ssl,
                        if lang == Lang::Th {
                            "เปิดใช้งาน HTTPS (สร้างใบรับรอง SSL อัตโนมัติ)"
                        } else {
                            "Enable HTTPS with a locally signed SSL certificate"
                        },
                    );
                    ui.end_row();

                    ui.label("");
                    ui.add_enabled(
                        d.host.ssl,
                        egui::Checkbox::new(
                            &mut d.host.force_https,
                            if lang == Lang::Th {
                                "บังคับเปลี่ยนเส้นทาง HTTP -> HTTPS อัตโนมัติ"
                            } else {
                                "Redirect HTTP to HTTPS automatically"
                            },
                        ),
                    );
                    ui.end_row();

                    ui.label(if lang == Lang::Th { "สถานะ" } else { "Enabled" });
                    ui.checkbox(&mut d.host.enabled, if lang == Lang::Th { "เปิดใช้งานลิงก์นี้" } else { "Active" });
                    ui.end_row();
                });

                let name = d.host.name.trim().to_lowercase();
                if (name.ends_with(".dev") || name.ends_with(".app")) && !d.host.ssl {
                    ui.colored_label(
                        YELLOW,
                        if lang == Lang::Th {
                            "เบราว์เซอร์บังคับ HTTPS สำหรับโดเมน .dev และ .app แนะนำให้เปิด HTTPS หรือใช้ .test"
                        } else {
                            "Browsers force HTTPS for .dev and .app - enable HTTPS or use .test"
                        },
                    );
                }
                if name.ends_with(".local") {
                    ui.colored_label(
                        YELLOW,
                        if lang == Lang::Th {
                            "โดเมน .local อาจช้าบน Windows (mDNS) แนะนำให้ใช้ .test แทน"
                        } else {
                            ".local can be slow on Windows (mDNS). .test is recommended."
                        },
                    );
                }
                if !d.error.is_empty() {
                    ui.colored_label(RED, &d.error);
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .button(RichText::new(if lang == Lang::Th { "💾 บันทึก" } else { "💾 Save" }).strong())
                        .clicked()
                    {
                        save = true;
                    }
                    if ui.button(if lang == Lang::Th { "ยกเลิก" } else { "Cancel" }).clicked() {
                        keep = false;
                    }
                });
            });

        if save {
            match self.validate_host(&mut d) {
                Ok(()) => {
                    if let Err(e) = sites::create_site_folder(&d.host.docroot, &d.host.name) {
                        d.error = format!("Cannot create folder: {e}");
                    } else {
                        match d.index {
                            Some(i) => self.settings.hosts[i] = d.host.clone(),
                            None => self.settings.hosts.push(d.host.clone()),
                        }
                        self.persist();
                        if self.snap.apache.is_running() {
                            self.send(Cmd::RestartApache);
                        } else {
                            self.send(Cmd::SyncHosts);
                        }
                        keep = false;
                    }
                }
                Err(e) => d.error = e,
            }
        }
        if keep {
            self.host_draft = Some(d);
        }
    }

    fn validate_host(&self, d: &mut HostDraft) -> Result<(), String> {
        d.host.name = d.host.name.trim().to_lowercase();
        d.host.aliases = d
            .aliases
            .split([',', ' ', ';'])
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        for n in d.host.all_names() {
            if !valid_hostname(&n) {
                return Err(format!(
                    "'{n}' {}",
                    self.tr(
                        "ไม่ใช่ชื่อโดเมนที่ถูกต้อง (ใช้ได้เฉพาะ a-z, 0-9, '-' และ '.' เช่น myshop.test)",
                        "is not a valid host name (letters, digits, '-' and '.').",
                    )
                ));
            }
        }
        if d.host.docroot.as_os_str().is_empty() {
            return Err(self
                .tr("กรุณาเลือกโฟลเดอร์เก็บไฟล์เว็บ", "Choose a document root folder.")
                .into());
        }
        for (i, other) in self.settings.hosts.iter().enumerate() {
            if Some(i) == d.index {
                continue;
            }
            for n in d.host.all_names() {
                if other.all_names().contains(&n) {
                    return Err(format!(
                        "'{n}' {}",
                        self.tr("ถูกใช้งานโดยลิงก์อื่นแล้ว", "is already used by another host.")
                    ));
                }
            }
        }
        Ok(())
    }

    fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(i) = self.confirm_delete else { return };
        if i >= self.settings.hosts.len() {
            self.confirm_delete = None;
            return;
        }
        let name = self.settings.hosts[i].name.clone();
        let lang = self.settings.lang;
        egui::Window::new(if lang == Lang::Th {
            "ยืนยันการลบลิงก์"
        } else {
            "Remove host"
        })
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label(if lang == Lang::Th {
                format!("ต้องการลบลิงก์ {name} ใช่หรือไม่? (ไฟล์เว็บไซต์ในโฟลเดอร์จะไม่ถูกลบ)")
            } else {
                format!("Remove {name}? The website files are NOT deleted.")
            });
            ui.horizontal(|ui| {
                if ui
                    .button(
                        RichText::new(if lang == Lang::Th {
                            "ลบลิงก์"
                        } else {
                            "Remove"
                        })
                        .color(RED),
                    )
                    .clicked()
                {
                    self.settings.hosts.remove(i);
                    self.confirm_delete = None;
                    self.persist();
                    if self.snap.apache.is_running() {
                        self.send(Cmd::RestartApache);
                    } else {
                        self.send(Cmd::SyncHosts);
                    }
                }
                if ui
                    .button(if lang == Lang::Th {
                        "ยกเลิก"
                    } else {
                        "Cancel"
                    })
                    .clicked()
                {
                    self.confirm_delete = None;
                }
            });
        });
    }

    // ------------------------------------------------------------ versions

    fn versions_tab(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        ui.horizontal_wrapped(|ui| {
            ui.heading(self.tr("จัดการเวอร์ชัน Apache / PHP / MySQL", "Server versions"));
            if ui
                .add_enabled(
                    self.import_rx.is_none(),
                    egui::Button::new(
                        RichText::new(self.tr("📦 นำเข้าไฟล์อัปเดต (.zip)…", "📦 Import .zip update…")).strong(),
                    ),
                )
                .on_hover_text(self.tr(
                    "เลือกไฟล์ .zip ของ Apache, PHP หรือ MySQL ที่ดาวน์โหลดมา เพื่อติดตั้งเวอร์ชันใหม่โดยอัตโนมัติ",
                    "Pick a downloaded Apache, PHP, or MySQL .zip archive to install and detect it automatically",
                ))
                .clicked()
            {
                if let Some(zip) = rfd::FileDialog::new()
                    .add_filter("ZIP archive", &["zip"])
                    .pick_file()
                {
                    let ctx = ui.ctx().clone();
                    self.start_zip_import(zip, &ctx);
                }
            }
            if ui.button(self.tr("➕ เพิ่มจากโฟลเดอร์…", "➕ Add folder…")).clicked() {
                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                    if stacks::detect_kind(&p).is_some() || p.is_dir() {
                        if !self.settings.extra_stack_paths.contains(&p) {
                            self.settings.extra_stack_paths.push(p);
                            self.persist();
                        }
                        self.rescan(ui.ctx());
                    }
                }
            }
            if ui.button(self.tr("🔄 สแกนใหม่", "🔄 Rescan")).clicked() {
                self.rescan(ui.ctx());
            }
            if ui.button(self.tr("📁 เปิดโฟลเดอร์ stacks", "📁 Open stacks folder")).clicked() {
                let p = paths::primary_stacks_dir();
                let _ = std::fs::create_dir_all(&p);
                open_path(&p);
            }
        });
        if self.import_rx.is_some() {
            ui.colored_label(
                YELLOW,
                self.tr(
                    "⏳ กำลังแตกไฟล์และตรวจสอบเวอร์ชัน กรุณารอสักครู่…",
                    "⏳ Extracting archive and detecting version…",
                ),
            );
        }
        ui.label(
            RichText::new(format!(
                "{} {}\\<apache|php|mysql>\\",
                self.tr(
                    "เมื่อมีเวอร์ชันใหม่ออกมา กดปุ่ม 'นำเข้าไฟล์อัปเดต (.zip)' หรือแตกไฟล์ไปไว้ที่",
                    "When a new version is released, click 'Import .zip update' or extract it into",
                ),
                paths::primary_stacks_dir().display()
            ))
            .weak(),
        );
        ui.horizontal(|ui| {
            ui.label(RichText::new(self.tr("ดาวน์โหลดเวอร์ชันทางการ:", "Official downloads:")).weak());
            ui.hyperlink_to("PHP for Windows", "https://windows.php.net/download/");
            ui.label("·");
            ui.hyperlink_to("Apache Lounge", "https://www.apachelounge.com/download/");
            ui.label("·");
            ui.hyperlink_to("MySQL Community (ZIP)", "https://dev.mysql.com/downloads/mysql/");
            ui.label("·");
            ui.hyperlink_to(
                "VC++ Redistributable",
                "https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist",
            );
        });
        ui.separator();

        let mut restart_apache = false;
        let mut restart_mysql = false;
        egui::ScrollArea::vertical().id_salt("versions").show(ui, |ui| {
            for kind in [Kind::Apache, Kind::Php, Kind::Mysql] {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(kind.label()).size(18.0).strong());
                    let label = if kind == Kind::Php {
                        if lang == Lang::Th {
                            "เวอร์ชันหลัก:"
                        } else {
                            "Default version:"
                        }
                    } else if lang == Lang::Th {
                        "เวอร์ชันที่ใช้งาน:"
                    } else {
                        "Active version:"
                    };
                    ui.label(label);
                    let sel: &mut String = match kind {
                        Kind::Apache => &mut self.settings.apache_version,
                        Kind::Php => &mut self.settings.default_php,
                        Kind::Mysql => &mut self.settings.mysql_version,
                    };
                    let before = sel.clone();
                    egui::ComboBox::from_id_salt(kind.folder())
                        .selected_text(if sel.is_empty() {
                            "—".to_string()
                        } else {
                            sel.clone()
                        })
                        .show_ui(ui, |ui| {
                            for s in self.inv.list(kind) {
                                ui.selectable_value(sel, s.version.clone(), &s.version);
                            }
                        });
                    if *sel != before {
                        match kind {
                            Kind::Mysql => restart_mysql = true,
                            _ => restart_apache = true,
                        }
                    }
                });
                let list: Vec<Stack> = self.inv.list(kind).to_vec();
                if list.is_empty() {
                    ui.colored_label(GRAY, format!("No {} found.", kind.label()));
                }
                egui::Grid::new(format!("grid_{}", kind.folder()))
                    .num_columns(3)
                    .striped(true)
                    .spacing([16.0, 6.0])
                    .show(ui, |ui| {
                        for s in &list {
                            ui.label(RichText::new(&s.version).monospace().strong());
                            if ui.link(s.path.display().to_string()).clicked() {
                                open_path(&s.path);
                            }
                            ui.horizontal(|ui| match kind {
                                Kind::Php => {
                                    if ui.small_button("Edit php.ini").clicked() {
                                        match php::ensure_ini(s, &self.settings) {
                                            Ok(p) => edit_file(&p),
                                            Err(e) => self.notice = Some((e.to_string(), true)),
                                        }
                                    }
                                    if ui
                                        .small_button("Reset php.ini")
                                        .on_hover_text("Regenerate php.ini from template")
                                        .clicked()
                                    {
                                        match php::write_ini(s, &self.settings) {
                                            Ok(_) => {
                                                self.notice = Some((
                                                    format!("php.ini for PHP {} regenerated.", s.version),
                                                    false,
                                                ));
                                                restart_apache = true;
                                            }
                                            Err(e) => self.notice = Some((e.to_string(), true)),
                                        }
                                    }
                                }
                                Kind::Mysql => {
                                    if ui.small_button("Data folder").clicked() {
                                        let d = mysql::version_dir(s);
                                        let _ = std::fs::create_dir_all(&d);
                                        open_path(&d);
                                    }
                                    if ui.small_button("my.custom.ini").clicked() {
                                        let p = mysql::ini_path(s).with_file_name("my.custom.ini");
                                        if !p.exists() {
                                            let _ = std::fs::create_dir_all(p.parent().unwrap());
                                            let _ = std::fs::write(&p, "[mysqld]\r\n");
                                        }
                                        edit_file(&p);
                                    }
                                }
                                Kind::Apache => {
                                    if ui.small_button("Generated httpd.conf").clicked() {
                                        let p = apache::conf_path(s);
                                        if p.exists() {
                                            edit_file(&p);
                                        } else {
                                            self.notice = Some((
                                                self.tr(
                                                    "ต้องสั่งรัน Apache อย่างน้อย 1 ครั้งเพื่อสร้างไฟล์ httpd.conf",
                                                    "Start Apache once to generate httpd.conf.",
                                                )
                                                .into(),
                                                false,
                                            ));
                                        }
                                    }
                                }
                            });
                            ui.end_row();
                        }
                    });
                ui.separator();
            }

            // phpMyAdmin management section
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("phpMyAdmin").size(18.0).strong());
                match &self.pma_info {
                    Some((_, ver)) => ui.colored_label(GREEN, format!("v{ver}")),
                    None => ui.colored_label(YELLOW, self.tr("ยังไม่ได้ติดตั้ง", "not installed")),
                };
                if ui
                    .add_enabled(
                        self.pma_rx.is_none(),
                        egui::Button::new(
                            self.tr("📥 ดาวน์โหลด / อัปเดตล่าสุดอัตโนมัติ", "📥 Download / Update latest"),
                        ),
                    )
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.start_pma_download(&ctx);
                }
                if ui
                    .add_enabled(
                        self.pma_rx.is_none(),
                        egui::Button::new(
                            self.tr("📦 นำเข้า phpMyAdmin (.zip)…", "📦 Import phpMyAdmin (.zip)…"),
                        ),
                    )
                    .clicked()
                {
                    if let Some(zip) = rfd::FileDialog::new()
                        .add_filter("ZIP archive", &["zip"])
                        .pick_file()
                    {
                        let ctx = ui.ctx().clone();
                        self.start_pma_zip_import(zip, &ctx);
                    }
                }
            });
            if self.pma_rx.is_some() {
                ui.colored_label(
                    YELLOW,
                    self.tr(
                        "⏳ กำลังดาวน์โหลดและติดตั้ง phpMyAdmin…",
                        "⏳ Downloading and installing phpMyAdmin…",
                    ),
                );
            }
            if let Some((dir, _)) = &self.pma_info {
                if ui.link(dir.display().to_string()).clicked() {
                    open_path(dir);
                }
            }
            ui.separator();

            if !self.settings.extra_stack_paths.is_empty() {
                ui.label(RichText::new(self.tr("โฟลเดอร์ภายนอกที่เพิ่มไว้", "Extra version folders")).strong());
                let mut remove = None;
                for (i, p) in self.settings.extra_stack_paths.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(p.display().to_string());
                        if ui.small_button("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    self.settings.extra_stack_paths.remove(i);
                    self.persist();
                    self.rescan(ui.ctx());
                }
            }
        });

        if restart_apache || restart_mysql {
            self.draft.apache_version = self.settings.apache_version.clone();
            self.draft.mysql_version = self.settings.mysql_version.clone();
            self.draft.default_php = self.settings.default_php.clone();
            self.persist();
            if restart_apache {
                self.restart_apache_if_running();
            }
            if restart_mysql && self.snap.mysql.is_running() {
                self.send(Cmd::RestartMysql);
            }
        }
    }

    // ------------------------------------------------------------ settings

    fn settings_tab(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        egui::ScrollArea::vertical().id_salt("settings").show(ui, |ui| {
            ui.heading(self.tr("ตั้งค่าพอร์ตและเซิร์ฟเวอร์", "Ports & servers"));
            ui.separator();
            egui::Grid::new("settings_grid").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                ui.label("Apache HTTP port");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.draft.http_port).range(1..=65535));
                    if ui.small_button("Standard (80/443/3306)").clicked() {
                        self.draft.http_port = 80;
                        self.draft.https_port = 443;
                        self.draft.mysql_port = 3306;
                    }
                    if ui.small_button("MAMP (8888/8890/8889)").clicked() {
                        self.draft.http_port = 8888;
                        self.draft.https_port = 8890;
                        self.draft.mysql_port = 8889;
                    }
                });
                ui.end_row();
                ui.label("Apache HTTPS port");
                ui.add(egui::DragValue::new(&mut self.draft.https_port).range(1..=65535));
                ui.end_row();
                ui.label("MySQL port");
                ui.add(egui::DragValue::new(&mut self.draft.mysql_port).range(1..=65535));
                ui.end_row();
                ui.label("PHP FastCGI base port");
                ui.add(egui::DragValue::new(&mut self.draft.php_base_port).range(1024..=60000));
                ui.end_row();
                ui.label(if lang == Lang::Th { "จำนวน PHP workers ต่อเวอร์ชัน" } else { "PHP workers per version" });
                ui.add(egui::DragValue::new(&mut self.draft.php_workers).range(1..=32));
                ui.end_row();
                ui.label("PHP timezone");
                ui.add(egui::TextEdit::singleline(&mut self.draft.php_timezone).hint_text("Asia/Bangkok").desired_width(200.0));
                ui.end_row();
                ui.label(if lang == Lang::Th { "โฟลเดอร์เก็บเว็บหลัก" } else { "Sites folder" });
                ui.horizontal(|ui| {
                    let mut s = self.draft.sites_root.display().to_string();
                    if ui.add(egui::TextEdit::singleline(&mut s).desired_width(320.0)).changed() {
                        self.draft.sites_root = PathBuf::from(s);
                    }
                    if ui.button(if lang == Lang::Th { "เลือก…" } else { "Browse…" }).clicked() {
                        if let Some(p) = rfd::FileDialog::new().pick_folder() {
                            self.draft.sites_root = p;
                        }
                    }
                });
                ui.end_row();
                ui.label(if lang == Lang::Th { "เครือข่าย LAN" } else { "Network" });
                ui.checkbox(
                    &mut self.draft.listen_lan,
                    if lang == Lang::Th {
                        "อนุญาตให้เครื่องอื่นในวง LAN เข้าชมเว็บได้ (0.0.0.0)"
                    } else {
                        "Allow access from other devices on the LAN (listen on 0.0.0.0)"
                    },
                );
                ui.end_row();
                ui.label("Windows hosts");
                ui.checkbox(
                    &mut self.draft.manage_hosts_file,
                    if lang == Lang::Th {
                        "อัปเดตไฟล์ hosts ของ Windows อัตโนมัติตามชื่อลิงก์"
                    } else {
                        "Add host names to the Windows hosts file automatically"
                    },
                );
                ui.end_row();
                ui.label(if lang == Lang::Th { "เริ่มต้นอัตโนมัติ" } else { "Startup" });
                ui.checkbox(
                    &mut self.draft.start_on_launch,
                    if lang == Lang::Th {
                        "สั่งรันเซิร์ฟเวอร์ทันทีเมื่อเปิดโปรแกรม Nivora"
                    } else {
                        "Start servers automatically when Nivora opens"
                    },
                );
                ui.end_row();
            });
            let dirty = self.settings_dirty();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        dirty,
                        egui::Button::new(
                            RichText::new(if lang == Lang::Th { "💾 บันทึกการตั้งค่า" } else { "💾 Save settings" }).strong(),
                        ),
                    )
                    .clicked()
                {
                    self.save_settings_draft();
                }
                if ui
                    .add_enabled(dirty, egui::Button::new(if lang == Lang::Th { "ยกเลิก" } else { "Revert" }))
                    .clicked()
                {
                    self.draft = self.settings.clone();
                }
                if dirty {
                    ui.colored_label(
                        YELLOW,
                        if lang == Lang::Th {
                            "มีการแก้ไขที่ยังไม่ได้บันทึก (เซิร์ฟเวอร์ที่รันอยู่จะรีสตาร์ทเมื่อบันทึก)"
                        } else {
                            "Unsaved changes - running servers restart when saved."
                        },
                    );
                }
            });

            ui.add_space(16.0);
            ui.heading("HTTPS (SSL Certificate Authority)");
            ui.separator();
            if self.ca_trusted.is_none() {
                self.ca_trusted = Some(certs::is_trusted());
            }
            let trusted = self.ca_trusted.unwrap_or(false);
            ui.horizontal(|ui| {
                ui.label(if lang == Lang::Th { "สถานะใบรับรอง Root CA:" } else { "Local Root CA:" });
                if !certs::ca_exists() {
                    ui.colored_label(GRAY, if lang == Lang::Th { "ยังไม่ถูกสร้าง (จะสร้างเมื่อเริ่มรัน HTTPS หรือกดปุ่มด้านล่าง)" } else { "not created yet" });
                } else if trusted {
                    ui.colored_label(GREEN, if lang == Lang::Th { "✔ Windows เชื่อถือแล้ว (ใช้งาน HTTPS สีเขียวได้ทันที)" } else { "✔ trusted by Windows" });
                } else {
                    ui.colored_label(YELLOW, if lang == Lang::Th { "⚠ ยังไม่ได้กดเชื่อถือ - เบราว์เซอร์จะแจ้งเตือนความปลอดภัย" } else { "⚠ not trusted yet - browsers will show a warning" });
                }
            });
            ui.label(
                RichText::new(if lang == Lang::Th {
                    "Nivora สร้าง Root CA ส่วนตัวในเครื่องคุณและออกใบรับรอง SSL ให้ทุกลิงก์อัตโนมัติ กด 'เชื่อถือใบรับรอง' เพียงครั้งเดียว Chrome และ Edge จะยอมรับ HTTPS ทุกเว็บของคุณ"
                } else {
                    "Nivora creates a local Root CA and signs SSL certificates for every HTTPS host automatically. Trust it once and Chrome / Edge accept all your local HTTPS sites."
                })
                .weak(),
            );
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(if lang == Lang::Th { "🔒 เชื่อถือใบรับรองใน Windows" } else { "🔒 Trust certificate" })
                    .clicked()
                {
                    match certs::trust_ca() {
                        Ok(_) => {
                            self.notice = Some((
                                self.tr(
                                    "เชื่อถือใบรับรองสำเร็จ! หากเบราว์เซอร์เปิดค้างอยู่ให้ปิดและเปิดใหม่",
                                    "Certificate trusted. Restart your browser if it still warns.",
                                )
                                .into(),
                                false,
                            ))
                        }
                        Err(e) => self.notice = Some((format!("{e:#}"), true)),
                    }
                    self.ca_trusted = None;
                }
                if ui
                    .button(if lang == Lang::Th { "ออกใบรับรองใหม่ทั้งหมด" } else { "Regenerate certificates" })
                    .clicked()
                {
                    match certs::regenerate_ca() {
                        Ok(_) => {
                            self.notice = Some((
                                self.tr(
                                    "สร้าง Root CA ใหม่แล้ว กรุณากด 'เชื่อถือใบรับรองใน Windows'",
                                    "New certificate authority created. Press 'Trust certificate'.",
                                )
                                .into(),
                                false,
                            ));
                            self.restart_apache_if_running();
                        }
                        Err(e) => self.notice = Some((format!("{e:#}"), true)),
                    }
                    self.ca_trusted = None;
                }
                if ui
                    .button(if lang == Lang::Th { "📁 เปิดโฟลเดอร์ใบรับรอง" } else { "📁 Certificates folder" })
                    .clicked()
                {
                    open_path(paths::certs_dir());
                }
            });
            ui.label(
                RichText::new(format!(
                    "Firefox: security.enterprise_roots.enabled = true (about:config) | CA file: {}",
                    certs::ca_cert_path().display()
                ))
                .weak()
                .size(12.0),
            );

            ui.add_space(16.0);
            ui.heading(if lang == Lang::Th { "MySQL & phpMyAdmin" } else { "MySQL & phpMyAdmin" });
            ui.separator();
            if ui
                .checkbox(
                    &mut self.settings.pma_auto_login,
                    if lang == Lang::Th {
                        "เข้าสู่ระบบ phpMyAdmin อัตโนมัติด้วยผู้ใช้ root (ติ๊กออกหากต้องการหน้าล็อกอินกรอกรหัสผ่าน)"
                    } else {
                        "Log into phpMyAdmin automatically as root (uncheck to show login screen)"
                    },
                )
                .changed()
            {
                self.draft.pma_auto_login = self.settings.pma_auto_login;
                self.persist();
                if let Some((dir, _)) = &self.pma_info {
                    let _ = phpmyadmin::configure(dir, &self.settings);
                }
            }
            ui.horizontal(|ui| {
                ui.label(format!(
                    "{}: {}",
                    if lang == Lang::Th { "รหัสผ่านปัจจุบัน" } else { "Current" },
                    mask(&self.settings.mysql_root_password, self.pw_show)
                ));
                ui.checkbox(&mut self.pw_show, if lang == Lang::Th { "แสดงรหัสผ่าน" } else { "show" });
            });
            ui.horizontal(|ui| {
                ui.label(if lang == Lang::Th { "รหัสผ่านใหม่:" } else { "New password:" });
                ui.add(egui::TextEdit::singleline(&mut self.pw_new).password(!self.pw_show).desired_width(180.0));
                let ok = self.snap.mysql.is_running() && !self.pw_new.is_empty();
                if ui
                    .add_enabled(ok, egui::Button::new(if lang == Lang::Th { "เปลี่ยนรหัสผ่าน" } else { "Change" }))
                    .clicked()
                {
                    let new = std::mem::take(&mut self.pw_new);
                    self.send(Cmd::ChangeMysqlPassword {
                        old: self.settings.mysql_root_password.clone(),
                        new: new.clone(),
                    });
                    self.settings.mysql_root_password = new.clone();
                    self.draft.mysql_root_password = new;
                    self.persist();
                }
                if !self.snap.mysql.is_running() {
                    ui.label(RichText::new(if lang == Lang::Th { "(ต้องสั่งรัน MySQL ก่อน)" } else { "(start MySQL first)" }).weak());
                }
            });

            ui.add_space(16.0);
            ui.heading(if lang == Lang::Th { "เกี่ยวกับโปรแกรม & ผู้พัฒนา" } else { "About & Credits" });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("⚡ Nivora v{}", env!("CARGO_PKG_VERSION"))).strong());
                ui.label("—");
                ui.label(if lang == Lang::Th {
                    "ริเริ่มและพัฒนาโดย"
                } else {
                    "Originally created by"
                });
                ui.hyperlink_to(RichText::new("i7anStudio").strong().color(ACCENT), "https://github.com/i7anStudio");
                ui.label("·");
                ui.hyperlink_to("GitHub Repository (i7anStudio/nivora)", "https://github.com/i7anStudio/nivora");
                ui.label("·");
                ui.hyperlink_to(
                    if lang == Lang::Th { "แจ้งปัญหา / ร่วมพัฒนา" } else { "Issues & Contributing" },
                    "https://github.com/i7anStudio/nivora/issues",
                );
            });
            ui.label(
                RichText::new(if lang == Lang::Th {
                    "ซอฟต์แวร์โอเพนซอร์สภายใต้สัญญาอนุญาต MIT License — สงวนสิทธิ์การอ้างอิงผู้ริเริ่มโปรเจกต์ i7anStudio ในทุกสำเนาและการพัฒนาต่อยอด"
                } else {
                    "Open-source under the MIT License — original creator attribution (Copyright © i7anStudio) applies to all copies and forks."
                })
                .weak(),
            );
            ui.horizontal(|ui| {
                ui.label("Data folder:");
                if ui.link(paths::data_dir().display().to_string()).clicked() {
                    open_path(paths::data_dir());
                }
            });
            ui.label(
                RichText::new(if paths::is_portable() {
                    "Portable mode is ON (portable.txt found next to nivora.exe)."
                } else {
                    "Tip: create an empty portable.txt next to nivora.exe to run in 100% Portable mode."
                })
                .weak(),
            );
        });
    }

    fn settings_dirty(&self) -> bool {
        let a = &self.draft;
        let b = &self.settings;
        a.http_port != b.http_port
            || a.https_port != b.https_port
            || a.mysql_port != b.mysql_port
            || a.php_base_port != b.php_base_port
            || a.php_workers != b.php_workers
            || a.php_timezone != b.php_timezone
            || a.sites_root != b.sites_root
            || a.listen_lan != b.listen_lan
            || a.manage_hosts_file != b.manage_hosts_file
            || a.start_on_launch != b.start_on_launch
    }

    fn save_settings_draft(&mut self) {
        let d = self.draft.clone();
        let s = &mut self.settings;
        let apache_change = d.http_port != s.http_port
            || d.https_port != s.https_port
            || d.php_base_port != s.php_base_port
            || d.php_workers != s.php_workers
            || d.php_timezone != s.php_timezone
            || d.listen_lan != s.listen_lan;
        let mysql_change = d.mysql_port != s.mysql_port || d.listen_lan != s.listen_lan;
        let tz_change = d.php_timezone != s.php_timezone;
        s.http_port = d.http_port;
        s.https_port = d.https_port;
        s.mysql_port = d.mysql_port;
        s.php_base_port = d.php_base_port;
        s.php_workers = d.php_workers;
        s.php_timezone = d.php_timezone.trim().to_string();
        s.sites_root = d.sites_root.clone();
        s.listen_lan = d.listen_lan;
        s.manage_hosts_file = d.manage_hosts_file;
        s.start_on_launch = d.start_on_launch;
        if tz_change {
            for st in self.inv.php.clone() {
                let _ = php::write_ini(&st, &self.settings);
            }
        }
        let _ = std::fs::create_dir_all(&self.settings.sites_root);
        self.persist();
        if apache_change {
            self.restart_apache_if_running();
        }
        if mysql_change && self.snap.mysql.is_running() {
            self.send(Cmd::RestartMysql);
        }
        self.notice = Some((self.tr("บันทึกการตั้งค่าเรียบร้อยแล้ว", "Settings saved.").into(), false));
    }

    // ------------------------------------------------------------ logs

    fn log_files(&self) -> Vec<(String, Option<PathBuf>)> {
        let mut v: Vec<(String, Option<PathBuf>)> = vec![
            ("Nivora activity".into(), None),
            ("Apache error log".into(), Some(apache::error_log())),
            ("Apache access log".into(), Some(apache::access_log())),
        ];
        for s in &self.inv.mysql {
            v.push((
                format!("MySQL {} error log", s.version),
                Some(mysql::error_log(s)),
            ));
        }
        for s in &self.inv.php {
            v.push((
                format!("PHP {} error log", s.version),
                Some(paths::logs_dir().join(format!("php_{}_error.log", s.version))),
            ));
        }
        v.push((
            "Apache console".into(),
            Some(paths::logs_dir().join("apache_console.log")),
        ));
        v
    }

    fn logs_tab(&mut self, ui: &mut egui::Ui) {
        let files = self.log_files();
        if self.log_choice >= files.len() {
            self.log_choice = 0;
        }
        let mut force = false;
        ui.horizontal(|ui| {
            ui.heading(self.tr("ล็อกการทำงาน (Logs)", "Logs"));
            let before = self.log_choice;
            egui::ComboBox::from_id_salt("log_choice")
                .width(260.0)
                .selected_text(files[self.log_choice].0.clone())
                .show_ui(ui, |ui| {
                    for (i, (name, _)) in files.iter().enumerate() {
                        ui.selectable_value(&mut self.log_choice, i, name);
                    }
                });
            if before != self.log_choice {
                force = true;
            }
            if ui.button("🔄 Refresh").clicked() {
                force = true;
            }
            if let Some(p) = &files[self.log_choice].1 {
                if ui.button("Open in Notepad").clicked() {
                    edit_file(p);
                }
                if ui.button("Clear").clicked() {
                    let _ = std::fs::write(p, "");
                    force = true;
                }
            } else if ui.button("Clear").clicked() {
                self.shared.lock().unwrap().log.clear();
                force = true;
            }
        });
        ui.separator();

        let stale = self
            .log_read
            .map(|t| t.elapsed() > Duration::from_millis(1500))
            .unwrap_or(true);
        if force || stale {
            self.log_text = match &files[self.log_choice].1 {
                None => self
                    .shared
                    .lock()
                    .unwrap()
                    .log
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n"),
                Some(p) => {
                    let t = tail_file(p, 128 * 1024);
                    if t.is_empty() {
                        "(empty)".to_string()
                    } else {
                        t
                    }
                }
            };
            self.log_read = Some(Instant::now());
        }
        egui::ScrollArea::both()
            .id_salt("log_view")
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.log_text.as_str())
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY),
                );
            });
        ui.ctx().request_repaint_after(Duration::from_millis(1500));
    }

    // ------------------------------------------------------------ bottom bar

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            dot(ui, state_color(&self.snap.apache));
            ui.label("Apache");
            dot(ui, state_color(&self.snap.mysql));
            ui.label("MySQL");
            ui.separator();
            let last = self
                .shared
                .lock()
                .unwrap()
                .log
                .back()
                .cloned()
                .unwrap_or_default();
            ui.label(RichText::new(last).weak());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.toggle_value(&mut self.show_activity, "Activity");
                ui.separator();
                ui.hyperlink_to(
                    RichText::new("by i7anStudio").size(12.0).weak(),
                    "https://github.com/i7anStudio",
                );
            });
        });
        if self.show_activity && self.tab != Tab::Logs {
            let lines: Vec<String> = {
                let s = self.shared.lock().unwrap();
                s.log.iter().rev().take(60).rev().cloned().collect()
            };
            egui::ScrollArea::vertical()
                .id_salt("activity")
                .max_height(110.0)
                .stick_to_bottom(true)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for l in lines {
                        let color = if l.contains("ERROR") {
                            RED
                        } else if l.contains("WARNING") {
                            YELLOW
                        } else {
                            ui.visuals().weak_text_color()
                        };
                        ui.label(RichText::new(l).monospace().size(12.0).color(color));
                    }
                });
        }
    }

    fn shutdown(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = self.tx.send(Cmd::Shutdown(tx));
        let _ = rx.recv_timeout(Duration::from_secs(45));
    }

    fn create_db_dialog(&mut self, ctx: &egui::Context) {
        if !self.create_db_open {
            return;
        }
        let lang = self.settings.lang;
        let mut close = false;
        let mut open_pma = false;
        egui::Window::new(if lang == Lang::Th {
            "➕ สร้างฐานข้อมูลใหม่ (MySQL)"
        } else {
            "➕ Create New Database (MySQL)"
        })
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label(if lang == Lang::Th {
                "ตั้งชื่อฐานข้อมูล (a-z, 0-9, _) ระบบจะสร้างด้วยรหัสภาษา utf8mb4_unicode_ci:"
            } else {
                "Database name (letters, digits, _), created with utf8mb4_unicode_ci:"
            });
            ui.add(
                egui::TextEdit::singleline(&mut self.new_db_name)
                    .hint_text("myshop_db")
                    .desired_width(280.0),
            );
            ui.add_space(6.0);
            let clean: String = self
                .new_db_name
                .trim()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !clean.is_empty(),
                        egui::Button::new(
                            RichText::new(if lang == Lang::Th {
                                "✔ สร้างฐานข้อมูล"
                            } else {
                                "✔ Create"
                            })
                            .strong(),
                        ),
                    )
                    .clicked()
                {
                    self.send(Cmd::CreateDatabase { name: clean.clone() });
                    self.notice = Some((
                        if lang == Lang::Th {
                            format!("สั่งสร้างฐานข้อมูล '{clean}' แล้ว สามารถจัดการตารางต่อใน phpMyAdmin ได้เลย")
                        } else {
                            format!("Created database '{clean}'. You can now manage tables in phpMyAdmin.")
                        },
                        false,
                    ));
                    self.new_db_name.clear();
                    close = true;
                }
                if ui
                    .button(if lang == Lang::Th {
                        "🗄 เปิด phpMyAdmin"
                    } else {
                        "🗄 Open phpMyAdmin"
                    })
                    .clicked()
                {
                    open_pma = true;
                    close = true;
                }
                if ui
                    .button(if lang == Lang::Th { "ปิด" } else { "Cancel" })
                    .clicked()
                {
                    close = true;
                }
            });
        });
        if open_pma {
            self.open_phpmyadmin(ctx);
        }
        if close {
            self.create_db_open = false;
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background(ctx);
        self.take_snapshot();

        if ctx.input(|i| i.viewport().close_requested()) {
            self.shutdown();
            return;
        }

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.add_space(6.0);
            self.top_bar(ui);
            ui.add_space(4.0);
        });
        egui::TopBottomPanel::bottom("bottom")
            .resizable(false)
            .show(ctx, |ui| {
                ui.add_space(3.0);
                self.bottom_bar(ui);
                ui.add_space(3.0);
            });
        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some((msg, is_err)) = self.notice.clone() {
                ui.horizontal(|ui| {
                    ui.colored_label(if is_err { RED } else { GREEN }, msg);
                    if ui.small_button("✖").clicked() {
                        self.notice = None;
                    }
                });
                ui.separator();
            }
            match self.tab {
                Tab::Dashboard => self.dashboard(ui),
                Tab::Hosts => self.hosts_tab(ui),
                Tab::Versions => self.versions_tab(ui),
                Tab::Settings => self.settings_tab(ui),
                Tab::Logs => self.logs_tab(ui),
            }
        });
        self.host_editor(ctx);
        self.delete_dialog(ctx);
        self.create_db_dialog(ctx);

        if self.snap.busy || self.scan_rx.is_some() || self.import_rx.is_some() || self.pma_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        } else {
            ctx.request_repaint_after(Duration::from_secs(2));
        }
    }
}

// ---------------------------------------------------------------- widgets

fn card(ui: &mut egui::Ui, title: &str, state: &State, lang: Lang, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_min_height(155.0);
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            dot(ui, state_color(state));
            ui.label(RichText::new(title).size(18.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(state_text(state, lang)).color(state_color(state)));
            });
        });
        ui.separator();
        body(ui);
    });
}

fn kv(ui: &mut egui::Ui, k: &str, v: String) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(k).weak());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(v).monospace());
        });
    });
}

fn dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 6.0, color);
}

fn state_color(s: &State) -> Color32 {
    match s {
        State::Running => GREEN,
        State::Starting | State::Stopping => YELLOW,
        State::Stopped => GRAY,
        State::Error(_) => RED,
    }
}

fn state_text(s: &State, lang: Lang) -> &'static str {
    match (s, lang) {
        (State::Running, Lang::Th) => "กำลังทำงาน",
        (State::Starting, Lang::Th) => "กำลังเริ่ม…",
        (State::Stopping, Lang::Th) => "กำลังหยุด…",
        (State::Stopped, Lang::Th) => "หยุดทำงาน",
        (State::Error(_), Lang::Th) => "เกิดข้อผิดพลาด",
        (State::Running, Lang::En) => "Running",
        (State::Starting, Lang::En) => "Starting…",
        (State::Stopping, Lang::En) => "Stopping…",
        (State::Stopped, Lang::En) => "Stopped",
        (State::Error(_), Lang::En) => "Error",
    }
}

fn mask(pw: &str, show: bool) -> String {
    if show {
        if pw.is_empty() {
            "(empty)".into()
        } else {
            pw.to_string()
        }
    } else {
        "•".repeat(pw.chars().count().clamp(4, 12))
    }
}

fn versions(list: &[Stack]) -> String {
    if list.is_empty() {
        return "none".into();
    }
    list.iter()
        .map(|s| s.version.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn setup_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    for (name, file) in [("leelawadee", "LeelawUI.ttf"), ("tahoma", "tahoma.ttf")] {
        if let Ok(bytes) = std::fs::read(Path::new(&windir).join("Fonts").join(file)) {
            fonts
                .font_data
                .insert(name.to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
            for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(fam).or_default().push(name.to_owned());
            }
            break;
        }
    }
    ctx.set_fonts(fonts);
    ctx.set_visuals(egui::Visuals::dark());
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dx12_warp_software_adapter_works() {
        use eframe::wgpu;
        let setup = build_wgpu_setup();
        let instance = wgpu::Instance::new(&setup.instance_descriptor);
        let adapters = instance.enumerate_adapters(wgpu::Backends::DX12);
        assert!(
            !adapters.is_empty(),
            "Expected DirectX 12 adapters (including Microsoft Basic Render Driver / WARP) on Windows"
        );
        for a in &adapters {
            let info = a.get_info();
            eprintln!("DX12 adapter: {} ({:?})", info.name, info.device_type);
        }
        // Verify our selector succeeds even when ONLY Cpu (WARP) adapters are available,
        // simulating a Windows VM / RDP / machine without OpenGL 2.0+ GPU drivers.
        let cpu_only: Vec<wgpu::Adapter> = adapters
            .into_iter()
            .filter(|a| a.get_info().device_type == wgpu::DeviceType::Cpu)
            .collect();
        if !cpu_only.is_empty() {
            let selector = setup.native_adapter_selector.as_ref().unwrap();
            let chosen = selector(&cpu_only, None).expect("WARP CPU adapter should be accepted");
            let desc = (setup.device_descriptor)(&chosen);
            // Poll the future without external executor using a simple spin/noop waker
            let fut = chosen.request_device(&desc, None);
            let res = block_on_simple(fut);
            assert!(res.is_ok(), "WARP device creation failed: {:?}", res.err());
        }
    }

    fn block_on_simple<F: std::future::Future>(fut: F) -> F::Output {
        use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
        fn noop(_: *const ()) {}
        fn clone(p: *const ()) -> RawWaker {
            RawWaker::new(p, &VTABLE)
        }
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
        let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
        let mut cx = Context::from_waker(&waker);
        let mut fut = std::pin::pin!(fut);
        loop {
            if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
