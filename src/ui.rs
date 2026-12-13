//! Clean, high-contrast Studio Desktop UI (`egui` / `eframe`) for Nivora.
//!
//! * Defaults to a crisp, readable **Light Studio Theme (`โทนสว่าง`)** with locked `egui::Theme`
//!   so Windows OS theme events never cause dark-text-on-dark-background mismatches, plus an
//!   optional 1-click Dark Theme toggle.
//! * Uses spacious 2x2 service cards, non-overlapping grid key-value rows, `show_inside` sidebar
//!   panels, and bidirectional scroll areas so text is never clipped or overlapped.
//! * Includes Zero-Token, Zero-Domain-Purchase organizational LAN domain sharing via native
//!   RFC 6762 mDNS (`https://<name>.local/`), built-in LAN DNS, and 1-click Cloudflare Quick Tunnels.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};

use crate::config::{valid_hostname, Host, HostKind, Lang, PythonPreset, Settings, LAN_PORTAL_HOST};
use crate::process::{edit_file, hidden, open_path, tail_file};
use crate::services::{self, Cmd, PoolInfo, PythonInfo, Shared, SharedRef, State, TunnelInfo, UiEvent};
use crate::stacks::{self, Inventory, Kind, Stack};
use crate::{
    apache, certs, hostsfile, icon, lan_portal, mysql, netinfo, paths, php, phpmyadmin, python,
    sites,
};

#[derive(Clone, Copy)]
struct Palette {
    canvas: Color32,
    sidebar: Color32,
    card: Color32,
    card_alt: Color32,
    border: Color32,
    text: Color32,
    muted: Color32,
    nav_active_bg: Color32,
    nav_active_border: Color32,
    nav_active_fg: Color32,
    accent: Color32,
    green_fg: Color32,
    green_btn: Color32,
    amber_fg: Color32,
    amber_bg: Color32,
    red_fg: Color32,
    red_btn: Color32,
    python_fg: Color32,
}

impl Palette {
    fn light() -> Self {
        Palette {
            canvas: Color32::from_rgb(242, 245, 250),
            sidebar: Color32::from_rgb(255, 255, 255),
            card: Color32::from_rgb(255, 255, 255),
            card_alt: Color32::from_rgb(245, 248, 252),
            border: Color32::from_rgb(212, 221, 234),
            text: Color32::from_rgb(15, 23, 42),
            muted: Color32::from_rgb(71, 85, 105),
            nav_active_bg: Color32::from_rgb(224, 242, 254),
            nav_active_border: Color32::from_rgb(2, 132, 199),
            nav_active_fg: Color32::from_rgb(12, 74, 110),
            accent: Color32::from_rgb(2, 132, 199),
            green_fg: Color32::from_rgb(21, 128, 61),
            green_btn: Color32::from_rgb(22, 163, 74),
            amber_fg: Color32::from_rgb(146, 64, 14),
            amber_bg: Color32::from_rgb(254, 243, 199),
            red_fg: Color32::from_rgb(185, 28, 28),
            red_btn: Color32::from_rgb(220, 38, 38),
            python_fg: Color32::from_rgb(180, 83, 9),
        }
    }

    fn dark() -> Self {
        Palette {
            canvas: Color32::from_rgb(13, 19, 33),
            sidebar: Color32::from_rgb(17, 25, 42),
            card: Color32::from_rgb(23, 33, 53),
            card_alt: Color32::from_rgb(16, 24, 40),
            border: Color32::from_rgb(45, 62, 94),
            text: Color32::from_rgb(241, 245, 249),
            muted: Color32::from_rgb(156, 172, 196),
            nav_active_bg: Color32::from_rgb(30, 58, 95),
            nav_active_border: Color32::from_rgb(56, 189, 248),
            nav_active_fg: Color32::from_rgb(255, 255, 255),
            accent: Color32::from_rgb(56, 189, 248),
            green_fg: Color32::from_rgb(74, 222, 128),
            green_btn: Color32::from_rgb(22, 163, 74),
            amber_fg: Color32::from_rgb(253, 224, 71),
            amber_bg: Color32::from_rgb(66, 48, 16),
            red_fg: Color32::from_rgb(248, 113, 113),
            red_btn: Color32::from_rgb(220, 38, 38),
            python_fg: Color32::from_rgb(250, 204, 21),
        }
    }
}

pub fn run() -> eframe::Result<()> {
    let force_glow = std::env::args().any(|a| a == "--glow");
    let make_viewport = || {
        egui::ViewportBuilder::default()
            .with_title("Nivora — Local & LAN Web Server Studio (Apache · PHP · Python · MySQL)")
            .with_inner_size([1220.0, 790.0])
            .with_min_inner_size([960.0, 620.0])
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
/// Windows's built-in Microsoft Basic Render Driver (WARP CPU rasterizer).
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
    Lan,
    Databases,
    Versions,
    Settings,
    Logs,
}

struct HostDraft {
    index: Option<usize>,
    host: Host,
    aliases: String,
    pip_packages: String,
    error: String,
}

#[derive(Clone, Default)]
struct Snap {
    apache: State,
    mysql: State,
    mdns: State,
    dns: State,
    dns_port: u16,
    apache_version: Option<String>,
    mysql_version: Option<String>,
    pools: Vec<PoolInfo>,
    python_apps: HashMap<String, PythonInfo>,
    tunnels: HashMap<String, TunnelInfo>,
    databases: Vec<mysql::DbInfo>,
    lan_ips: Vec<String>,
    lan_ports: HashMap<String, u16>,
    busy: bool,
}

pub struct App {
    settings: Settings,
    draft: Settings,
    applied_dark: Option<bool>,
    inv: Inventory,
    scan_rx: Option<Receiver<Inventory>>,
    import_rx: Option<Receiver<anyhow::Result<Stack>>>,
    pma_rx: Option<Receiver<anyhow::Result<(PathBuf, String)>>>,
    ca_rx: Option<Receiver<bool>>,
    pma_info: Option<(PathBuf, String)>,
    create_db_open: bool,
    new_db_name: String,
    new_db_create_user: bool,
    new_db_user: String,
    new_db_pass: String,
    show_system_dbs: bool,
    confirm_drop_db: Option<String>,
    first_scan: bool,
    shared: SharedRef,
    tx: Sender<Cmd>,
    snap: Snap,
    tab: Tab,
    host_filter: String,
    host_kind_filter: Option<HostKind>,
    host_draft: Option<HostDraft>,
    confirm_delete: Option<usize>,
    log_choice: usize,
    log_text: String,
    log_read: Option<Instant>,
    pw_new: String,
    pw_show: bool,
    ca_trusted: Option<bool>,
    missing_hosts: Vec<String>,
    hosts_checked: Option<Instant>,
    notice: Option<(String, bool)>,
    show_activity: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_fonts(&cc.egui_ctx);
        let mut settings = Settings::load();
        if settings.lan_default_host.is_empty() {
            settings.lan_default_host = LAN_PORTAL_HOST.into();
        }
        apply_theme(&cc.egui_ctx, settings.ui_dark_mode);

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
            applied_dark: Some(settings.ui_dark_mode),
            draft: settings.clone(),
            settings,
            inv: Inventory::default(),
            scan_rx: None,
            import_rx: None,
            pma_rx: None,
            ca_rx: None,
            pma_info: phpmyadmin::find_dir().map(|d| {
                let v = phpmyadmin::read_version(&d).unwrap_or_else(|| "installed".into());
                (d, v)
            }),
            create_db_open: false,
            new_db_name: String::new(),
            new_db_create_user: false,
            new_db_user: String::new(),
            new_db_pass: String::new(),
            show_system_dbs: false,
            confirm_drop_db: None,
            first_scan: true,
            shared,
            tx,
            snap: Snap::default(),
            tab: Tab::Dashboard,
            host_filter: String::new(),
            host_kind_filter: None,
            host_draft: None,
            confirm_delete: None,
            log_choice: 0,
            log_text: String::new(),
            log_read: None,
            pw_new: String::new(),
            pw_show: false,
            ca_trusted: None,
            missing_hosts: Vec::new(),
            hosts_checked: None,
            notice: None,
            show_activity: false,
        };
        app.rescan(&cc.egui_ctx);
        app
    }

    fn pal(&self) -> Palette {
        if self.settings.ui_dark_mode {
            Palette::dark()
        } else {
            Palette::light()
        }
    }

    fn tr<'a>(&self, th: &'a str, en: &'a str) -> &'a str {
        tl(self.settings.lang, th, en)
    }

    // ------------------------------------------------------------ background & state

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

    fn refresh_ca_trust(&mut self, ctx: &egui::Context) {
        if self.ca_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let ok = certs::is_trusted();
            let _ = tx.send(ok);
            ctx.request_repaint();
        });
        self.ca_rx = Some(rx);
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.ca_rx {
            if let Ok(ok) = rx.try_recv() {
                self.ca_rx = None;
                self.ca_trusted = Some(ok);
            }
        } else if self.ca_trusted.is_none() && self.settings.needs_local_ca() {
            self.refresh_ca_trust(ctx);
        }

        if self
            .hosts_checked
            .map(|t| t.elapsed() > Duration::from_secs(4))
            .unwrap_or(true)
        {
            self.missing_hosts = hostsfile::missing_names(&self.settings);
            self.hosts_checked = Some(Instant::now());
        }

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
            (Kind::Python, &mut s.default_python),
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
        self.draft.default_python = self.settings.default_python.clone();
        self.pma_info = phpmyadmin::find_dir().map(|d| {
            let v = phpmyadmin::read_version(&d).unwrap_or_else(|| "installed".into());
            (d, v)
        });
        services::log(
            &self.shared,
            format!(
                "Found: Apache [{}]  PHP [{}]  MySQL [{}]  Python [{}]",
                versions(&self.inv.apache),
                versions(&self.inv.php),
                versions(&self.inv.mysql),
                versions(&self.inv.python),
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
        self.hosts_checked = None;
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
        let (snap, events) = {
            let mut s = self.shared.lock().unwrap();
            let snap = Snap {
                apache: s.apache.clone(),
                mysql: s.mysql.clone(),
                mdns: s.mdns.clone(),
                dns: s.dns.clone(),
                dns_port: s.dns_port,
                apache_version: s.apache_version.clone(),
                mysql_version: s.mysql_version.clone(),
                pools: s.pools.clone(),
                python_apps: s.python_apps.clone(),
                tunnels: s.tunnels.clone(),
                databases: s.databases.clone(),
                lan_ips: s.lan_ips.clone(),
                lan_ports: s.lan_ports.clone(),
                busy: s.busy,
            };
            let events: Vec<UiEvent> = s.events.drain(..).collect();
            (snap, events)
        };
        self.snap = snap;
        for ev in events {
            match ev {
                UiEvent::Notice { msg, error } => {
                    self.notice = Some((msg, error));
                }
                UiEvent::MysqlPasswordChanged(new_pw) => {
                    self.settings.mysql_root_password = new_pw.clone();
                    self.draft.mysql_root_password = new_pw;
                    self.persist();
                }
            }
        }
    }

    fn any_running(&self) -> bool {
        self.snap.apache.is_active()
            || self.snap.mysql.is_active()
            || self.snap.python_apps.values().any(|p| p.state.is_active())
    }

    fn is_busy(&self) -> bool {
        self.snap.busy
            || self.scan_rx.is_some()
            || self.import_rx.is_some()
            || self.pma_rx.is_some()
    }

    fn effective_lan_ports(&self) -> HashMap<String, u16> {
        if self.snap.lan_ports.is_empty() {
            self.settings.configured_lan_ports()
        } else {
            self.snap.lan_ports.clone()
        }
    }

    fn open_log_for(&mut self, target_label_substr: &str) {
        let files = self.log_files();
        if let Some((idx, _)) = files
            .iter()
            .enumerate()
            .find(|(_, (name, _))| name.contains(target_label_substr))
        {
            self.log_choice = idx;
            self.log_read = None;
        }
        self.tab = Tab::Logs;
    }

    fn reveal_server_admin_script(&mut self) {
        let ports = self.effective_lan_ports();
        match lan_portal::write_server_admin_script(&self.settings, &ports) {
            Ok(bat) => {
                let _ = hidden("explorer.exe")
                    .arg(format!("/select,{}", bat.display()))
                    .spawn();
                self.notice = Some((
                    self.tr(
                        "เปิดโฟลเดอร์แล้ว! คลิกขวาที่ 'Nivora-Server-Admin-Setup.bat' -> 'Run as administrator' ครั้งเดียวจบ",
                        "Opened folder! Right-click 'Nivora-Server-Admin-Setup.bat' -> 'Run as administrator' once.",
                    )
                    .into(),
                    false,
                ));
            }
            Err(e) => self.notice = Some((format!("{e:#}"), true)),
        }
    }

    // ------------------------------------------------------------ Left Sidebar (Non-Overlapping)

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        let pal = self.pal();

        // Pin bottom controls cleanly inside a nested bottom panel so they NEVER overlap nav items!
        egui::TopBottomPanel::bottom("sidebar_footer_panel")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(pal.sidebar)
                    .inner_margin(Margin::symmetric(0, 6)),
            )
            .show_inside(ui, |ui| {
                ui.add_space(4.0);
                let pma_btn = egui::Button::new(
                    RichText::new(tl(lang, "🗄  เปิด phpMyAdmin", "🗄  Open phpMyAdmin"))
                        .size(13.5)
                        .strong()
                        .color(pal.accent),
                )
                .fill(pal.card_alt)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(8))
                .min_size(egui::vec2(ui.available_width(), 33.0));
                if ui
                    .add(pma_btn)
                    .on_hover_text(phpmyadmin::url(&self.settings))
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.open_phpmyadmin(&ctx);
                }

                ui.add_space(6.0);
                ui.columns(2, |cols| {
                    let theme_lbl = if self.settings.ui_dark_mode {
                        tl(lang, "☀ โทนสว่าง", "☀ Light")
                    } else {
                        tl(lang, "🌙 โทนมืด", "🌙 Dark")
                    };
                    if cols[0]
                        .add_sized(
                            [cols[0].available_width(), 28.0],
                            egui::Button::new(RichText::new(theme_lbl).size(12.0)),
                        )
                        .clicked()
                    {
                        self.settings.ui_dark_mode = !self.settings.ui_dark_mode;
                        self.draft.ui_dark_mode = self.settings.ui_dark_mode;
                        self.persist();
                    }

                    let lang_lbl = match lang {
                        Lang::Th => "🇹🇭 ไทย",
                        Lang::En => "🇬🇧 EN",
                    };
                    if cols[1]
                        .add_sized(
                            [cols[1].available_width(), 28.0],
                            egui::Button::new(RichText::new(lang_lbl).size(12.0)),
                        )
                        .clicked()
                    {
                        self.settings.lang = match lang {
                            Lang::Th => Lang::En,
                            Lang::En => Lang::Th,
                        };
                        self.draft.lang = self.settings.lang;
                        self.persist();
                    }
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.hyperlink_to(
                        RichText::new("Created by i7anStudio")
                            .size(11.0)
                            .color(pal.muted),
                        "https://github.com/i7anStudio",
                    );
                });
            });

        // Main scrollable sidebar navigation
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.sidebar))
            .show_inside(ui, |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("⚡ NIVORA").size(20.5).strong().color(pal.accent));
                    badge_pill(
                        ui,
                        &format!("v{}", env!("CARGO_PKG_VERSION")),
                        pal.card_alt,
                        pal.muted,
                    );
                });

                let running = self.any_running();
                ui.horizontal(|ui| {
                    dot(ui, if running { pal.green_fg } else { pal.muted });
                    ui.label(
                        RichText::new(if running {
                            tl(lang, "ระบบกำลังทำงาน", "Servers online")
                        } else {
                            tl(lang, "หยุดทำงานอยู่", "Servers stopped")
                        })
                        .size(12.5)
                        .color(if running { pal.green_fg } else { pal.muted }),
                    );
                    if self.is_busy() {
                        ui.add(egui::Spinner::new().size(13.0));
                    }
                });

                ui.add_space(10.0);
                let (main_lbl, main_col) = if running {
                    (
                        tl(lang, "■  หยุดเซิร์ฟเวอร์", "■  Stop Servers"),
                        pal.red_btn,
                    )
                } else {
                    (
                        tl(lang, "▶  เริ่มรันเซิร์ฟเวอร์", "▶  Start Servers"),
                        pal.green_btn,
                    )
                };
                let start_btn = egui::Button::new(
                    RichText::new(main_lbl)
                        .size(14.5)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(main_col)
                .corner_radius(CornerRadius::same(8))
                .min_size(egui::vec2(ui.available_width(), 37.0));
                if ui.add_enabled(!self.snap.busy, start_btn).clicked() {
                    self.send(if running { Cmd::StopAll } else { Cmd::StartAll });
                }

                ui.add_space(12.0);
                ui.separator();
                ui.add_space(6.0);

                let host_count = self.settings.enabled_hosts().count().to_string();
                let tun_active = self
                    .snap
                    .tunnels
                    .values()
                    .any(|t| t.state.is_active());
                let share_badge = if tun_active {
                    Some(("LIVE", pal.green_fg))
                } else if self.settings.listen_lan {
                    Some(("LAN", pal.accent))
                } else {
                    None
                };

                let user_db_count = self
                    .snap
                    .databases
                    .iter()
                    .filter(|d| !mysql::is_system_db(&d.name))
                    .count()
                    .to_string();
                let db_badge = if self.snap.mysql.is_running() {
                    Some((user_db_count.as_str(), pal.green_fg))
                } else {
                    None
                };

                let nav_items: &[(Tab, &str, Option<(&str, Color32)>)] = &[
                    (
                        Tab::Dashboard,
                        tl(lang, "🏠  ภาพรวมระบบ", "🏠  Dashboard"),
                        None,
                    ),
                    (
                        Tab::Hosts,
                        tl(lang, "🌐  จัดการลิงก์เว็บไซต์", "🌐  Websites & Links"),
                        Some((&host_count, pal.accent)),
                    ),
                    (
                        Tab::Lan,
                        tl(lang, "🚀  แชร์เว็บ & วง LAN", "🚀  Online & LAN Share"),
                        share_badge,
                    ),
                    (
                        Tab::Databases,
                        tl(lang, "🗄  จัดการฐานข้อมูล", "🗄  Databases"),
                        db_badge,
                    ),
                    (
                        Tab::Versions,
                        tl(lang, "📦  เวอร์ชันโปรแกรม", "📦  Server Versions"),
                        None,
                    ),
                    (
                        Tab::Settings,
                        tl(lang, "⚙  ตั้งค่า & HTTPS", "⚙  Settings & HTTPS"),
                        None,
                    ),
                    (
                        Tab::Logs,
                        tl(lang, "📄  บันทึกล็อก", "📄  System Logs"),
                        None,
                    ),
                ];

                egui::ScrollArea::vertical()
                    .id_salt("sidebar_nav_scroll")
                    .show(ui, |ui| {
                        for (tab, label, pill) in nav_items {
                            let active = self.tab == *tab;
                            let fill = if active {
                                pal.nav_active_bg
                            } else {
                                Color32::TRANSPARENT
                            };
                            let stroke = if active {
                                Stroke::new(1.0_f32, pal.nav_active_border)
                            } else {
                                Stroke::NONE
                            };
                            let txt_col = if active { pal.nav_active_fg } else { pal.text };
                            let resp = egui::Frame::new()
                                .fill(fill)
                                .stroke(stroke)
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        let r = RichText::new(*label).size(14.0).color(txt_col);
                                        ui.label(if active { r.strong() } else { r });
                                        if let Some((b_txt, b_col)) = pill {
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    badge_pill(ui, b_txt, pal.card, *b_col);
                                                },
                                            );
                                        }
                                    });
                                })
                                .response
                                .interact(egui::Sense::click());
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() {
                                self.tab = *tab;
                            }
                            ui.add_space(3.0);
                        }
                    });
            });
    }

    // ------------------------------------------------------------ Action Alerts Strip

    fn action_alerts_strip(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal();
        let need_ca = self.settings.needs_local_ca() && self.ca_trusted == Some(false);
        let need_hosts = !self.missing_hosts.is_empty();
        if !need_ca && !need_hosts {
            return;
        }
        let missing = self.missing_hosts.clone();
        egui::Frame::new()
            .fill(pal.amber_bg)
            .stroke(Stroke::new(1.0_f32, pal.amber_fg.gamma_multiply(0.45)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if need_ca {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(self.tr(
                                "🔒 ยังไม่ได้กดเชื่อถือใบรับรอง HTTPS ในเครื่องนี้ (สำหรับโดเมนจำลอง .test)",
                                "🔒 Local HTTPS Root CA is not trusted on this PC yet",
                            ))
                            .strong()
                            .color(pal.amber_fg),
                        );
                        let btn = egui::Button::new(
                            RichText::new(self.tr("🔒 กดเชื่อถือ HTTPS", "🔒 Trust HTTPS"))
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.green_btn);
                        if ui.add(btn).clicked() {
                            if certs::trust_ca().is_ok() {
                                self.ca_trusted = None;
                            }
                        }
                    });
                }
                if need_ca && need_hosts {
                    ui.separator();
                }
                if need_hosts {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "⚠ {}: {}",
                                self.tr(
                                    "โดเมนจำลองยังไม่ได้อยู่ในไฟล์ hosts ของเครื่องนี้",
                                    "Domains not yet in local Windows hosts",
                                ),
                                missing.join(", ")
                            ))
                            .strong()
                            .color(pal.amber_fg),
                        );
                        if ui
                            .button(self.tr(
                                "🛡 ตั้งค่า Server ครั้งเดียวจบ",
                                "🛡 Run Server Setup",
                            ))
                            .clicked()
                        {
                            self.reveal_server_admin_script();
                        }
                        if ui
                            .button(self.tr(
                                "⚡ เปลี่ยนเป็น .local (ใช้ในวง LAN องค์กร)",
                                "⚡ Switch to .local (LAN Domain)",
                            ))
                            .clicked()
                        {
                            for h in &mut self.settings.hosts {
                                if missing.iter().any(|m| m.eq_ignore_ascii_case(&h.name)) {
                                    let next = netinfo::to_mdns_local_domain(&h.name);
                                    if h.name != next && !h.aliases.contains(&h.name) {
                                        h.aliases.push(h.name.clone());
                                    }
                                    h.name = next;
                                }
                            }
                            self.settings.listen_lan = true;
                            self.draft.listen_lan = true;
                            self.persist();
                            self.restart_apache_if_running();
                        }
                        if ui
                            .button(self.tr("⚡ แปลงเป็น .localhost", "⚡ Use .localhost"))
                            .clicked()
                        {
                            for h in &mut self.settings.hosts {
                                if missing.iter().any(|m| m.eq_ignore_ascii_case(&h.name)) {
                                    h.name = netinfo::to_localhost_domain(&h.name);
                                }
                            }
                            self.persist();
                            self.restart_apache_if_running();
                        }
                    });
                }
            });
        ui.add_space(12.0);
    }

    // ------------------------------------------------------------ 1. Dashboard (Spacious 2x2 Cards)

    fn dashboard(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        let pal = self.pal();

        page_header(
            ui,
            pal,
            self.tr("ภาพรวมระบบ (Dashboard)", "System Overview"),
            self.tr(
                "ควบคุมการทำงานของเซิร์ฟเวอร์ ฐานข้อมูล และเปิดเข้าใช้งานโปรเจกต์เว็บไซต์ทั้งหมด",
                "Monitor services, databases, and launch your active web projects",
            ),
            |ui| {
                if ui
                    .button(self.tr("🔄 รีสตาร์ททั้งหมด", "🔄 Restart All"))
                    .clicked()
                {
                    self.send(Cmd::RestartAll);
                }
                if ui
                    .button(
                        RichText::new(self.tr("🐍 เพิ่มโปรเจกต์ Python", "🐍 New Python App"))
                            .color(pal.python_fg)
                            .strong(),
                    )
                    .clicked()
                {
                    self.new_host_draft(HostKind::Python);
                }
                if ui
                    .button(RichText::new(self.tr("➕ เพิ่มเว็บ PHP", "➕ New PHP Site")).strong())
                    .clicked()
                {
                    self.new_host_draft(HostKind::PhpStatic);
                }
            },
        );

        egui::ScrollArea::vertical()
            .id_salt("dashboard_main_scroll")
            .show(ui, |ui| {
                if self.inv.is_empty() && self.scan_rx.is_none() {
                    section_card(ui, pal, |ui| {
                        ui.colored_label(
                            pal.red_fg,
                            format!(
                                "{} {}\\apache|php|mysql",
                                tl(
                                    lang,
                                    "ยังไม่พบ Apache / PHP / MySQL — ไปที่เมนู '📦 เวอร์ชันโปรแกรม' เพื่อนำเข้าไฟล์ .zip หรือวางโฟลเดอร์ไว้ใน",
                                    "No server stacks found — open '📦 Server Versions' to import ZIPs or place folders in",
                                ),
                                paths::primary_stacks_dir().display()
                            ),
                        );
                    });
                    ui.add_space(10.0);
                }

                self.action_alerts_strip(ui);

                // Row 1 of 2x2 spacious Service Cards: Apache + MySQL
                let mut go_share = false;
                ui.columns(2, |cols| {
                    let ap = self.snap.apache.clone();
                    service_card(&mut cols[0], pal, "Apache Web Server", &ap, lang, |ui| {
                        kv_grid(
                            ui,
                            pal,
                            "ap_kv",
                            &[
                                (
                                    tl(lang, "เวอร์ชัน", "Version"),
                                    self.snap
                                        .apache_version
                                        .clone()
                                        .unwrap_or_else(|| dash_empty(&self.settings.apache_version)),
                                ),
                                (
                                    "HTTP / HTTPS",
                                    if self.settings.any_ssl() {
                                        format!(
                                            "{} / {}",
                                            self.settings.http_port, self.settings.https_port
                                        )
                                    } else {
                                        self.settings.http_port.to_string()
                                    },
                                ),
                            ],
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(!ap.is_active(), egui::Button::new("▶ Start"))
                                .clicked()
                            {
                                self.send(Cmd::StartApache);
                            }
                            if ui
                                .add_enabled(ap.is_active(), egui::Button::new("■ Stop"))
                                .clicked()
                            {
                                self.send(Cmd::StopApache);
                            }
                            if ui
                                .add_enabled(ap.is_running(), egui::Button::new("🔄 Restart"))
                                .clicked()
                            {
                                self.send(Cmd::RestartApache);
                            }
                        });
                    });

                    let my = self.snap.mysql.clone();
                    service_card(&mut cols[1], pal, "MySQL Database", &my, lang, |ui| {
                        kv_grid(
                            ui,
                            pal,
                            "my_kv",
                            &[
                                (
                                    tl(lang, "เวอร์ชัน", "Version"),
                                    self.snap
                                        .mysql_version
                                        .clone()
                                        .unwrap_or_else(|| dash_empty(&self.settings.mysql_version)),
                                ),
                                (
                                    tl(lang, "พอร์ต / ผู้ใช้", "Port / User"),
                                    format!("{} (root)", self.settings.mysql_port),
                                ),
                            ],
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(!my.is_active(), egui::Button::new("▶ Start"))
                                .clicked()
                            {
                                self.send(Cmd::StartMysql);
                            }
                            if ui
                                .add_enabled(my.is_active(), egui::Button::new("■ Stop"))
                                .clicked()
                            {
                                self.send(Cmd::StopMysql);
                            }
                            if ui
                                .add_enabled(
                                    my.is_running(),
                                    egui::Button::new(tl(lang, "➕ สร้าง DB", "➕ New DB")),
                                )
                                .clicked()
                            {
                                self.create_db_open = true;
                            }
                            if ui
                                .button(tl(lang, "🗄 จัดการ DB", "🗄 Databases"))
                                .clicked()
                            {
                                self.tab = Tab::Databases;
                            }
                            if ui
                                .add_enabled(my.is_running(), egui::Button::new("CLI"))
                                .clicked()
                            {
                                self.open_mysql_shell();
                            }
                        });
                    });
                });

                ui.add_space(10.0);

                // Row 2 of 2x2 spacious Service Cards: PHP/Python + Online & LAN Share
                ui.columns(2, |cols| {
                    let py_running = self
                        .snap
                        .python_apps
                        .values()
                        .filter(|p| p.state.is_running())
                        .count();
                    let rt_state = if !self.snap.pools.is_empty() || py_running > 0 {
                        State::Running
                    } else {
                        State::Stopped
                    };
                    service_card(&mut cols[0], pal, "PHP & Python Runtimes", &rt_state, lang, |ui| {
                        let php_summary = if let Some(first_pool) = self.snap.pools.first() {
                            let alive: usize = self.snap.pools.iter().map(|p| p.alive).sum();
                            let total: usize = self.snap.pools.iter().map(|p| p.ports.len()).sum();
                            format!("{} ({alive}/{total} workers)", first_pool.version)
                        } else {
                            dash_empty(&self.settings.default_php)
                        };
                        kv_grid(
                            ui,
                            pal,
                            "rt_kv",
                            &[
                                ("PHP FastCGI", php_summary),
                                (
                                    "Python",
                                    format!(
                                        "{} ({py_running} active)",
                                        dash_empty(&self.settings.default_python)
                                    ),
                                ),
                            ],
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            if let Some(st) =
                                self.inv.pick(Kind::Php, &self.settings.default_php).cloned()
                            {
                                if ui.button("📝 Edit php.ini").clicked() {
                                    if let Ok(p) = php::ensure_ini(&st, &self.settings) {
                                        edit_file(&p);
                                    }
                                }
                            }
                            if ui
                                .button(tl(lang, "📁 โฟลเดอร์ htdocs", "📁 Sites folder"))
                                .clicked()
                            {
                                let _ = std::fs::create_dir_all(&self.settings.sites_root);
                                open_path(&self.settings.sites_root);
                            }
                        });
                    });

                    let active_tunnels = self
                        .snap
                        .tunnels
                        .values()
                        .filter(|t| t.state.is_running())
                        .count();
                    let share_state = if active_tunnels > 0
                        || (self.settings.listen_lan && self.snap.apache.is_running())
                    {
                        State::Running
                    } else {
                        State::Stopped
                    };
                    service_card(
                        &mut cols[1],
                        pal,
                        tl(lang, "แชร์เว็บ & วง LAN (Zero-Install)", "Online & LAN Sharing"),
                        &share_state,
                        lang,
                        |ui| {
                            let ip_txt = self
                                .snap
                                .lan_ips
                                .first()
                                .cloned()
                                .unwrap_or_else(|| "127.0.0.1".into());
                            let mode_txt = if active_tunnels > 0 {
                                format!("{active_tunnels} HTTPS Online")
                            } else if self.settings.listen_lan {
                                if self.snap.mdns.is_running() {
                                    format!("โดเมน .local ({ip_txt})")
                                } else {
                                    format!("LAN {ip_txt}")
                                }
                            } else {
                                tl(lang, "เฉพาะในเครื่อง (127.0.0.1)", "Local only (127.0.0.1)").into()
                            };
                            kv_grid(
                                ui,
                                pal,
                                "lan_kv",
                                &[
                                    ("Server IP", ip_txt),
                                    (tl(lang, "โหมดแชร์", "Share status"), mode_txt),
                                ],
                            );
                            ui.add_space(6.0);
                            if ui
                                .button(
                                    RichText::new(tl(
                                        lang,
                                        "🚀 ตั้งค่าแชร์เว็บแบบไม่ต้องติดตั้งที่เครื่องอื่น →",
                                        "🚀 Configure Zero-Install Sharing →",
                                    ))
                                    .color(pal.accent)
                                    .strong(),
                                )
                                .clicked()
                            {
                                go_share = true;
                            }
                        },
                    );
                });
                if go_share {
                    self.tab = Tab::Lan;
                }

                ui.add_space(14.0);

                // Active Websites Table Card
                section_card(ui, pal, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(tl(
                                lang,
                                "เว็บไซต์และโปรเจกต์ที่เปิดใช้งาน (Active Websites)",
                                "Active Websites & Projects",
                            ))
                            .size(16.0)
                            .strong()
                            .color(pal.text),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .button(tl(lang, "จัดการลิงก์ทั้งหมด →", "Manage all links →"))
                                .clicked()
                            {
                                self.tab = Tab::Hosts;
                            }
                        });
                    });
                    ui.separator();

                    let apache_running = self.snap.apache.is_running();
                    let hosts_snapshot: Vec<Host> = self.settings.enabled_hosts().cloned().collect();
                    let mut open_log_target: Option<String> = None;

                    egui::ScrollArea::horizontal()
                        .id_salt("dash_sites_hscroll")
                        .show(ui, |ui| {
                            egui::Grid::new("dash_hosts_grid")
                                .num_columns(5)
                                .striped(true)
                                .spacing([18.0, 10.0])
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(tl(lang, "ชื่อลิงก์ (Domain)", "Domain"))
                                            .strong()
                                            .color(pal.muted),
                                    );
                                    ui.label(
                                        RichText::new(tl(lang, "รันไทม์", "Runtime"))
                                            .strong()
                                            .color(pal.muted),
                                    );
                                    ui.label(
                                        RichText::new(tl(lang, "โฟลเดอร์", "Folder"))
                                            .strong()
                                            .color(pal.muted),
                                    );
                                    ui.label(
                                        RichText::new(tl(lang, "สถานะ / ควบคุม", "Controls"))
                                            .strong()
                                            .color(pal.muted),
                                    );
                                    ui.label(
                                        RichText::new(tl(lang, "เปิดเข้าเว็บ", "Launch"))
                                            .strong()
                                            .color(pal.muted),
                                    );
                                    ui.end_row();

                                    for h in &hosts_snapshot {
                                        ui.horizontal(|ui| {
                                            if h.is_python() {
                                                ui.colored_label(pal.python_fg, "🐍");
                                            } else {
                                                ui.colored_label(pal.accent, "🐘");
                                            }
                                            ui.label(RichText::new(&h.name).strong().color(pal.text));
                                            if h.has_custom_ssl() {
                                                badge_pill(ui, "Real SSL", pal.card_alt, pal.green_fg);
                                            }
                                        });

                                        if h.is_python() {
                                            let info = self.snap.python_apps.get(&h.name);
                                            let py_port = info.map(|i| i.port).unwrap_or_else(|| {
                                                self.settings.effective_python_port(&h.name)
                                            });
                                            let st = info.map(|i| &i.state).unwrap_or(&State::Stopped);
                                            ui.horizontal(|ui| {
                                                dot(ui, state_color(st, pal));
                                                ui.colored_label(
                                                    pal.python_fg,
                                                    format!("Python :{py_port}"),
                                                );
                                            });
                                        } else {
                                            let ver = if h.php.is_empty() {
                                                &self.settings.default_php
                                            } else {
                                                &h.php
                                            };
                                            ui.label(format!("PHP {ver}"));
                                        }

                                        if ui
                                            .link(short_path(&h.docroot, 36))
                                            .on_hover_text(h.docroot.display().to_string())
                                            .clicked()
                                        {
                                            open_path(&h.docroot);
                                        }

                                        if h.is_python() {
                                            let info = self.snap.python_apps.get(&h.name);
                                            let st = info.map(|i| &i.state).unwrap_or(&State::Stopped);
                                            let is_act = st.is_active();
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .add_enabled(
                                                        !is_act,
                                                        egui::Button::new("▶").small(),
                                                    )
                                                    .clicked()
                                                {
                                                    self.send(Cmd::StartPython(h.name.clone()));
                                                }
                                                if ui
                                                    .add_enabled(
                                                        is_act,
                                                        egui::Button::new("■").small(),
                                                    )
                                                    .clicked()
                                                {
                                                    self.send(Cmd::StopPython(h.name.clone()));
                                                }
                                                if ui
                                                    .add_enabled(
                                                        st.is_running(),
                                                        egui::Button::new("🔄").small(),
                                                    )
                                                    .clicked()
                                                {
                                                    self.send(Cmd::RestartPython(h.name.clone()));
                                                }
                                                if ui.small_button("📄").clicked() {
                                                    open_log_target =
                                                        Some(format!("Python ({})", h.name));
                                                }
                                            });
                                        } else if let Some(tun) = self.snap.tunnels.get(&h.name) {
                                            if !tun.url.is_empty() {
                                                if ui
                                                    .small_button("🌍 คัดลอกลิงก์ออนไลน์")
                                                    .on_hover_text(&tun.url)
                                                    .clicked()
                                                {
                                                    ui.ctx().copy_text(tun.url.clone());
                                                    self.notice =
                                                        Some((format!("Copied: {}", tun.url), false));
                                                }
                                            } else {
                                                ui.label(RichText::new("Tunnel…").color(pal.muted));
                                            }
                                        } else {
                                            ui.label(RichText::new("พร้อมใช้งาน").color(pal.muted));
                                        }

                                        ui.horizontal(|ui| {
                                            if h.ssl {
                                                let url = h.url(
                                                    true,
                                                    self.settings.http_port,
                                                    self.settings.https_port,
                                                );
                                                if ui
                                                    .add_enabled(
                                                        apache_running,
                                                        egui::Button::new("🔒 HTTPS"),
                                                    )
                                                    .on_hover_text(&url)
                                                    .clicked()
                                                {
                                                    open_path(&url);
                                                }
                                            }
                                            let http_url = h.url(
                                                false,
                                                self.settings.http_port,
                                                self.settings.https_port,
                                            );
                                            if ui
                                                .add_enabled(
                                                    apache_running,
                                                    egui::Button::new("🌐 HTTP"),
                                                )
                                                .on_hover_text(&http_url)
                                                .clicked()
                                            {
                                                open_path(&http_url);
                                            }
                                        });
                                        ui.end_row();
                                    }
                                });
                        });
                    if let Some(lbl) = open_log_target {
                        self.open_log_for(&lbl);
                    }
                });

                self.render_error_cards(ui, pal);
            });
    }

    fn render_error_cards(&self, ui: &mut egui::Ui, pal: Palette) {
        for (name, st) in [("Apache", &self.snap.apache), ("MySQL", &self.snap.mysql)] {
            if let State::Error(e) = st {
                ui.add_space(10.0);
                section_card(ui, pal, |ui| {
                    ui.colored_label(pal.red_fg, RichText::new(format!("{name} Error")).strong());
                    egui::ScrollArea::vertical()
                        .id_salt(name)
                        .max_height(110.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new(e).monospace().size(12.0));
                        });
                });
            }
        }
        for (host_name, info) in &self.snap.python_apps {
            if let State::Error(e) = &info.state {
                ui.add_space(8.0);
                section_card(ui, pal, |ui| {
                    ui.colored_label(
                        pal.red_fg,
                        RichText::new(format!("Python ({host_name}) Error")).strong(),
                    );
                    egui::ScrollArea::vertical()
                        .id_salt(format!("py_err_{host_name}"))
                        .max_height(100.0)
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
            .creation_flags(0x0000_0010)
            .spawn();
    }

    // ------------------------------------------------------------ 2. Websites & Links (Hosts)

    fn new_host_draft(&mut self, kind: HostKind) {
        self.host_draft = Some(HostDraft {
            index: None,
            host: Host {
                name: String::new(),
                kind,
                ssl: true,
                ..Default::default()
            },
            aliases: String::new(),
            pip_packages: String::new(),
            error: String::new(),
        });
    }

    fn hosts_tab(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        let pal = self.pal();

        page_header(
            ui,
            pal,
            self.tr("จัดการลิงก์เว็บไซต์ (Websites & Links)", "Websites & Links"),
            self.tr(
                "สร้างและแก้ไขชื่อโดเมนสำหรับเว็บ PHP และโปรเจกต์ Python พร้อมกำหนดใบรับรอง SSL",
                "Create and manage custom domains for PHP and Python web projects",
            ),
            |ui| {
                if ui
                    .button(
                        RichText::new(self.tr("🐍 เพิ่มโปรเจกต์ Python", "🐍 Add Python Project"))
                            .color(pal.python_fg)
                            .strong(),
                    )
                    .clicked()
                {
                    self.new_host_draft(HostKind::Python);
                }
                if ui
                    .button(
                        RichText::new(self.tr("➕ เพิ่มเว็บ PHP / Static", "➕ Add PHP Site")).strong(),
                    )
                    .clicked()
                {
                    self.new_host_draft(HostKind::PhpStatic);
                }
            },
        );

        self.action_alerts_strip(ui);

        // Search & Filter Card
        let mut go_lan = false;
        section_card(ui, pal, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.host_filter)
                        .hint_text(tl(
                            lang,
                            "🔍 ค้นหาชื่อลิงก์หรือโฟลเดอร์…",
                            "🔍 Filter domains or folders…",
                        ))
                        .desired_width(240.0),
                );
                if !self.host_filter.is_empty() && ui.small_button("✖").clicked() {
                    self.host_filter.clear();
                }
                ui.separator();
                ui.selectable_value(&mut self.host_kind_filter, None, tl(lang, "ทั้งหมด", "All"));
                ui.selectable_value(
                    &mut self.host_kind_filter,
                    Some(HostKind::PhpStatic),
                    "🐘 PHP / Web",
                );
                ui.selectable_value(
                    &mut self.host_kind_filter,
                    Some(HostKind::Python),
                    "🐍 Python",
                );
                ui.separator();
                if ui
                    .button(
                        RichText::new(tl(
                            lang,
                            "🚀 แชร์ลิงก์ให้เครื่องอื่นเข้าได้โดยไม่ต้องติดตั้ง →",
                            "🚀 Zero-Install Sharing →",
                        ))
                        .color(pal.accent),
                    )
                    .clicked()
                {
                    go_lan = true;
                }
            });
        });
        if go_lan {
            self.tab = Tab::Lan;
        }
        ui.add_space(10.0);

        let mut changed = false;
        let mut trust_now = false;
        let mut edit: Option<usize> = None;
        let mut open_log_target: Option<String> = None;
        let query = self.host_filter.trim().to_lowercase();
        let kind_filter = self.host_kind_filter;

        section_card(ui, pal, |ui| {
            egui::ScrollArea::both().id_salt("hosts_list").show(ui, |ui| {
                egui::Grid::new("hosts_grid")
                    .num_columns(6)
                    .striped(true)
                    .spacing([18.0, 10.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new(tl(lang, "เปิด", "On")).strong().color(pal.muted));
                        ui.label(
                            RichText::new(tl(lang, "ชื่อลิงก์ / โดเมน", "Domain"))
                                .strong()
                                .color(pal.muted),
                        );
                        ui.label(
                            RichText::new(tl(lang, "รันไทม์", "Runtime"))
                                .strong()
                                .color(pal.muted),
                        );
                        ui.label(RichText::new("HTTPS / SSL").strong().color(pal.muted));
                        ui.label(
                            RichText::new(tl(lang, "โฟลเดอร์โปรเจกต์", "Project Folder"))
                                .strong()
                                .color(pal.muted),
                        );
                        ui.label(
                            RichText::new(tl(lang, "จัดการ", "Actions"))
                                .strong()
                                .color(pal.muted),
                        );
                        ui.end_row();

                        let n = self.settings.hosts.len();
                        for i in 0..n {
                            if let Some(kf) = kind_filter {
                                if self.settings.hosts[i].kind != kf {
                                    continue;
                                }
                            }
                            if !query.is_empty() {
                                let h_ref = &self.settings.hosts[i];
                                let hit = h_ref.name.to_lowercase().contains(&query)
                                    || h_ref
                                        .docroot
                                        .to_string_lossy()
                                        .to_lowercase()
                                        .contains(&query)
                                    || h_ref
                                        .aliases
                                        .iter()
                                        .any(|a| a.to_lowercase().contains(&query));
                                if !hit {
                                    continue;
                                }
                            }

                            let py_port =
                                self.settings.effective_python_port(&self.settings.hosts[i].name);
                            let h = &mut self.settings.hosts[i];
                            if ui.checkbox(&mut h.enabled, "").changed() {
                                changed = true;
                            }

                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&h.name).strong().color(pal.text));
                                    if h.is_python() {
                                        let m = python::normalize_mount_path(&h.python.mount_path);
                                        if m != "/" {
                                            badge_pill(ui, &m, pal.card_alt, pal.python_fg);
                                        }
                                    }
                                });
                                if !h.aliases.is_empty() {
                                    ui.label(
                                        RichText::new(h.aliases.join(", "))
                                            .color(pal.muted)
                                            .size(11.5),
                                    );
                                }
                            });

                            if h.is_python() {
                                let host_name = h.name.clone();
                                let info = self.snap.python_apps.get(&host_name);
                                let st = info.map(|p| &p.state).unwrap_or(&State::Stopped);
                                ui.horizontal(|ui| {
                                    dot(ui, state_color(st, pal));
                                    ui.colored_label(pal.python_fg, format!("Python :{py_port}"));
                                });
                            } else {
                                let php_txt = if h.php.is_empty() {
                                    format!("PHP {}", dash_empty(&self.settings.default_php))
                                } else {
                                    format!("PHP {}", h.php)
                                };
                                ui.label(php_txt);
                            }

                            let has_real_ssl = h.has_custom_ssl();
                            ui.horizontal(|ui| {
                                if ui.checkbox(&mut h.ssl, "").changed() {
                                    if h.ssl && !has_real_ssl && self.ca_trusted == Some(false) {
                                        trust_now = true;
                                    }
                                    changed = true;
                                }
                                if has_real_ssl {
                                    badge_pill(ui, "SSL จริง", pal.card_alt, pal.green_fg);
                                }
                            });

                            if ui
                                .link(short_path(&h.docroot, 32))
                                .on_hover_text(h.docroot.display().to_string())
                                .clicked()
                            {
                                open_path(&h.docroot);
                            }

                            let host_name = self.settings.hosts[i].name.clone();
                            let is_py = self.settings.hosts[i].is_python();
                            let prefer_https = self.settings.hosts[i].ssl;
                            let url = self.settings.hosts[i].url(
                                prefer_https,
                                self.settings.http_port,
                                self.settings.https_port,
                            );
                            let docroot = self.settings.hosts[i].docroot.clone();

                            ui.horizontal(|ui| {
                                if is_py {
                                    let st = self
                                        .snap
                                        .python_apps
                                        .get(&host_name)
                                        .map(|p| &p.state)
                                        .unwrap_or(&State::Stopped);
                                    if st.is_active() {
                                        if ui.small_button("■").clicked() {
                                            self.send(Cmd::StopPython(host_name.clone()));
                                        }
                                        if ui.small_button("🔄").clicked() {
                                            self.send(Cmd::RestartPython(host_name.clone()));
                                        }
                                    } else if ui.small_button("▶").clicked() {
                                        self.send(Cmd::StartPython(host_name.clone()));
                                    }
                                    if ui.small_button("📄").clicked() {
                                        open_log_target = Some(format!("Python ({host_name})"));
                                    }
                                }
                                if ui.button("🌐 เปิด").on_hover_text(&url).clicked() {
                                    open_path(&url);
                                }
                                if ui
                                    .button(tl(lang, "✏ แก้ไข", "✏ Edit"))
                                    .clicked()
                                {
                                    edit = Some(i);
                                }
                                if ui
                                    .button("💻")
                                    .on_hover_text(tl(lang, "เปิดใน VS Code", "Open in VS Code"))
                                    .clicked()
                                {
                                    if hidden("code.cmd").arg(&docroot).spawn().is_err() {
                                        open_path(&docroot);
                                    }
                                }
                                if host_name != "localhost" && ui.button("🗑").clicked() {
                                    self.confirm_delete = Some(i);
                                }
                            });
                            ui.end_row();
                        }
                    });
            });
        });

        if let Some(lbl) = open_log_target {
            self.open_log_for(&lbl);
        }
        if let Some(i) = edit {
            let h = self.settings.hosts[i].clone();
            self.host_draft = Some(HostDraft {
                index: Some(i),
                aliases: h.aliases.join(", "),
                pip_packages: String::new(),
                host: h,
                error: String::new(),
            });
        }
        if trust_now && certs::trust_ca().is_ok() {
            self.ca_trusted = None;
        }
        if changed {
            self.persist();
            self.restart_apache_if_running();
        }
    }

    // ------------------------------------------------------------ 3. Organizational LAN (.local) & Online Sharing

    fn lan_tab(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        let pal = self.pal();
        let primary_ip = self
            .snap
            .lan_ips
            .first()
            .cloned()
            .unwrap_or_else(|| "127.0.0.1".into());
        let http_port = self.settings.http_port;
        let https_port = self.settings.https_port;
        let portal_url = if http_port == 80 {
            format!("http://{primary_ip}/__nivora__/")
        } else {
            format!("http://{primary_ip}:{http_port}/__nivora__/")
        };
        let ca_url = if http_port == 80 {
            format!("http://{primary_ip}/nivora-ca.crt")
        } else {
            format!("http://{primary_ip}:{http_port}/nivora-ca.crt")
        };

        page_header(
            ui,
            pal,
            self.tr(
                "แชร์เว็บ & วง LAN องค์กร (ฟรี · ไม่ต้องซื้อโดเมน · ไม่ใช้ Token)",
                "Organizational LAN & Online Sharing (Free · Custom Domain · No Tokens)",
            ),
            self.tr(
                "เปิดเข้าใช้งานผ่านชื่อโดเมน .local และ HTTPS ได้ทุกเครื่องในวง LAN โดยไม่ต้องจำเลข IP",
                "Open your sites via custom .local HTTPS domains across your LAN without raw IP addresses",
            ),
            |ui| {
                if ui
                    .button(self.tr(
                        "🛡 เปิดพอร์ต Firewall เครื่อง Server",
                        "🛡 Open Server Firewall",
                    ))
                    .clicked()
                {
                    self.reveal_server_admin_script();
                }
            },
        );

        let mut lan_changed = false;
        let mut convert_to_local = false;
        let mut copied_msg: Option<String> = None;
        let mut tunnel_cmd: Option<Cmd> = None;

        egui::ScrollArea::vertical().id_salt("lan_scroll").show(ui, |ui| {
            // =========================================================================
            // MAIN CARD: Simple 1-Switch Organizational `.local` Domain Table
            // =========================================================================
            section_card(ui, pal, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let toggle_txt = RichText::new(tl(
                        lang,
                        "เปิดแชร์ชื่อโดเมน .local และ HTTPS ให้ทุกเครื่องในวง LAN ขององค์กรเข้าได้อัตโนมัติ (ฟรี)",
                        "Enable automatic .local custom domains & HTTPS across your organization's LAN (Free)",
                    ))
                    .size(15.0)
                    .strong()
                    .color(pal.text);
                    if ui
                        .checkbox(&mut self.settings.listen_lan, toggle_txt)
                        .changed()
                    {
                        self.draft.listen_lan = self.settings.listen_lan;
                        lan_changed = true;
                    }

                    if !self.snap.lan_ips.is_empty() {
                        badge_pill(
                            ui,
                            &format!("IP: {}", self.snap.lan_ips.join(", ")),
                            pal.card_alt,
                            pal.accent,
                        );
                    }
                    if self.settings.listen_lan && self.snap.mdns.is_running() {
                        badge_pill(
                            ui,
                            tl(lang, "mDNS .local พร้อมใช้งาน", "mDNS .local Active"),
                            pal.card_alt,
                            pal.green_fg,
                        );
                    }
                });

                // Show a 1-click `.local` upgrade helper if any custom host uses `.test`, `.dev`, or `www.`
                let non_local_exists = self.settings.enabled_hosts().any(|h| {
                    h.name != "localhost"
                        && !h.name.to_lowercase().ends_with(".localhost")
                        && !netinfo::is_single_label_local(&h.name)
                });
                if non_local_exists {
                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(pal.amber_bg)
                        .stroke(Stroke::new(1.0_f32, pal.amber_fg.gamma_multiply(0.45)))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(tl(
                                        lang,
                                        "💡 แนะนำใช้นามสกุล .local (เช่น mywebsite.local — ห้ามใช้ .dev เพราะ Chrome บล็อก SSL ภายใน) เพื่อให้เครื่องอื่นในวง LAN เข้าชื่อโดเมนได้ทันทีโดยไม่ต้องติดตั้งสคริปต์",
                                        "💡 Use single-label .local (e.g. mywebsite.local — avoid .dev which Chrome HSTS blocks) so LAN PCs & phones resolve names automatically.",
                                    ))
                                    .size(12.5)
                                    .color(pal.amber_fg),
                                );
                                let conv_btn = egui::Button::new(
                                    RichText::new(tl(
                                        lang,
                                        "⚡ เปลี่ยนชื่อลิงก์เป็น .local อัตโนมัติ",
                                        "⚡ Convert domains to .local",
                                    ))
                                    .strong()
                                    .color(Color32::WHITE),
                                )
                                .fill(pal.accent);
                                if ui.add(conv_btn).clicked() {
                                    convert_to_local = true;
                                }
                            });
                        });
                }

                ui.add_space(6.0);
                ui.separator();

                let effective_ports = self.effective_lan_ports();
                let hosts_list: Vec<Host> = self.settings.enabled_hosts().cloned().collect();

                egui::ScrollArea::horizontal()
                    .id_salt("lan_main_table_h")
                    .show(ui, |ui| {
                        egui::Grid::new("lan_main_grid")
                            .num_columns(4)
                            .striped(true)
                            .spacing([18.0, 10.0])
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(tl(lang, "โปรเจกต์", "Project"))
                                        .strong()
                                        .color(pal.muted),
                                );
                                ui.label(
                                    RichText::new(tl(
                                        lang,
                                        "ลิงก์ชื่อโดเมนในองค์กร (เครื่องอื่นใน LAN เปิดได้เลย)",
                                        "Organization LAN Domain URL (No IP needed)",
                                    ))
                                    .strong()
                                    .color(pal.muted),
                                );
                                ui.label(
                                    RichText::new(tl(lang, "ลิงก์ IP สำรอง", "Backup IP Link"))
                                        .strong()
                                        .color(pal.muted),
                                );
                                ui.label(
                                    RichText::new(tl(
                                        lang,
                                        "แชร์ออกนอกองค์กร (ฟรี · ไม่ใช้ Token)",
                                        "External Link (Free · No Token)",
                                    ))
                                    .strong()
                                    .color(pal.muted),
                                );
                                ui.end_row();

                                for h in &hosts_list {
                                    let suffix = h.mount_suffix();
                                    let local_https_url = netinfo::lan_local_url(
                                        &h.name,
                                        h.ssl,
                                        http_port,
                                        https_port,
                                        &suffix,
                                    );
                                    let local_http_url = netinfo::lan_local_url(
                                        &h.name,
                                        false,
                                        http_port,
                                        https_port,
                                        &suffix,
                                    );

                                    // Col 1: Project Name
                                    ui.horizontal(|ui| {
                                        if h.is_python() {
                                            ui.colored_label(pal.python_fg, "🐍");
                                        } else {
                                            ui.colored_label(pal.accent, "🐘");
                                        }
                                        ui.label(RichText::new(&h.name).strong().color(pal.text));
                                    });

                                    // Col 2: `.local` Organization LAN Domain URL
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&local_https_url)
                                                .monospace()
                                                .strong()
                                                .color(pal.green_fg),
                                        );
                                        if ui
                                            .small_button(tl(lang, "📋 คัดลอก", "📋 Copy"))
                                            .on_hover_text(&local_https_url)
                                            .clicked()
                                        {
                                            ui.ctx().copy_text(local_https_url.clone());
                                            copied_msg = Some(format!("Copied: {local_https_url}"));
                                        }
                                        if h.ssl
                                            && !h.force_https
                                            && ui
                                                .small_button("HTTP")
                                                .on_hover_text(&local_http_url)
                                                .clicked()
                                        {
                                            ui.ctx().copy_text(local_http_url.clone());
                                            copied_msg = Some(format!("Copied: {local_http_url}"));
                                        }
                                        if ui
                                            .small_button(tl(lang, "🌐 เปิด", "🌐 Open"))
                                            .on_hover_text(&local_https_url)
                                            .clicked()
                                        {
                                            open_path(&local_https_url);
                                        }
                                    });

                                    // Col 3: Backup Direct IP URL
                                    let ip_url = if let Some(&lp) = effective_ports.get(&h.name) {
                                        netinfo::lan_dedicated_port_url(&primary_ip, h.ssl, lp, &suffix)
                                    } else {
                                        netinfo::lan_ip_url(
                                            &primary_ip,
                                            h.ssl,
                                            http_port,
                                            https_port,
                                            &suffix,
                                        )
                                    };
                                    if ui
                                        .small_button(format!("📋 {ip_url}"))
                                        .on_hover_text(&ip_url)
                                        .clicked()
                                    {
                                        ui.ctx().copy_text(ip_url.clone());
                                        copied_msg = Some(format!("Copied: {ip_url}"));
                                    }

                                    // Col 4: Optional 1-Click External HTTPS Link (Zero Token!)
                                    let tun = self.snap.tunnels.get(&h.name);
                                    ui.horizontal(|ui| {
                                        match tun {
                                            Some(t) if !t.url.is_empty() => {
                                                if ui
                                                    .small_button(tl(lang, "📋 ลิงก์ออนไลน์", "📋 Public URL"))
                                                    .on_hover_text(&t.url)
                                                    .clicked()
                                                {
                                                    ui.ctx().copy_text(t.url.clone());
                                                    copied_msg = Some(format!("Copied: {}", t.url));
                                                }
                                                if ui
                                                    .small_button("🌐")
                                                    .on_hover_text(&t.url)
                                                    .clicked()
                                                {
                                                    open_path(&t.url);
                                                }
                                                let stop_b = egui::Button::new(
                                                    RichText::new("■").color(Color32::WHITE),
                                                )
                                                .small()
                                                .fill(pal.red_btn);
                                                if ui.add(stop_b).clicked() {
                                                    tunnel_cmd = Some(Cmd::StopTunnel(h.name.clone()));
                                                }
                                            }
                                            Some(t) if matches!(t.state, State::Starting) => {
                                                ui.add(egui::Spinner::new().size(13.0));
                                                if ui.small_button("■").clicked() {
                                                    tunnel_cmd = Some(Cmd::StopTunnel(h.name.clone()));
                                                }
                                            }
                                            _ => {
                                                if ui
                                                    .small_button(tl(
                                                        lang,
                                                        "🌍 สร้างลิงก์ออนไลน์",
                                                        "🌍 Share Online",
                                                    ))
                                                    .clicked()
                                                {
                                                    tunnel_cmd = Some(Cmd::StartTunnel(h.name.clone()));
                                                }
                                            }
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                    });

                ui.add_space(8.0);
                ui.label(
                    RichText::new(tl(
                        lang,
                        "💡 วิธีใช้งานง่ายๆ: ส่งลิงก์ https://ชื่อโปรเจกต์.local/ ให้คอมพิวเตอร์หรือมือถือในวง LAN เปิดได้เลย (ไม่ต้องแก้ hosts ไม่ต้องใช้ Token) — ครั้งแรกหากเบราว์เซอร์แจ้งเตือนใบรับรองภายใน ให้กด Advanced -> Proceed (หรือหากไม่ต้องการกด Proceed ให้ปิด Force HTTPS เพื่อเข้าผ่าน http://ชื่อโปรเจกต์.local/ ได้เช่นกัน)",
                        "💡 Tip: Share https://<project>.local/ directly with any PC or phone on the same Wi-Fi/LAN. On first HTTPS visit, click Advanced -> Proceed (or deploy nivora-ca.crt via AD Group Policy for organization-wide green padlock).",
                    ))
                    .size(12.0)
                    .color(pal.muted),
                );
            });

            ui.add_space(10.0);

            // =========================================================================
            // COLLAPSED EXTRA OPTIONS: Router DNS / Org CA File / LAN Portal
            // =========================================================================
            section_card(ui, pal, |ui| {
                egui::CollapsingHeader::new(
                    RichText::new(tl(
                        lang,
                        "⚙ ตัวเลือกเพิ่มเติมสำหรับฝ่าย IT องค์กร (หน้าสารบัญ LAN Portal / ไฟล์ใบรับรอง SSL / Router DNS)",
                        "⚙ Advanced Organization IT Options (LAN Portal / Root CA / Router DNS Port 53)",
                    ))
                    .strong()
                    .color(pal.text),
                )
                .default_open(false)
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                self.snap.apache.is_running(),
                                egui::Button::new(tl(lang, "🗂 เปิดหน้าสารบัญเว็บ LAN Portal", "🗂 Open LAN Portal")),
                            )
                            .on_hover_text(&portal_url)
                            .clicked()
                        {
                            open_path(&portal_url);
                        }
                        if ui
                            .add_enabled(
                                self.snap.apache.is_running(),
                                egui::Button::new(tl(
                                    lang,
                                    "📥 ดาวน์โหลดใบรับรององค์กร (nivora-ca.crt)",
                                    "📥 Download Org Root CA (nivora-ca.crt)",
                                )),
                            )
                            .on_hover_text(&ca_url)
                            .clicked()
                        {
                            open_path(&ca_url);
                        }
                        let ps_cmd = lan_portal::client_setup_command(&primary_ip, http_port);
                        if ui
                            .button(tl(
                                lang,
                                "📋 คัดลอกคำสั่งติดตั้ง 🔒 ปลอดภัยถาวร (ทางเลือก)",
                                "📋 Copy Optional CA Trust Command",
                            ))
                            .on_hover_text(&ps_cmd)
                            .clicked()
                        {
                            ui.ctx().copy_text(ps_cmd.clone());
                            copied_msg = Some(format!("Copied: {ps_cmd}"));
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .checkbox(
                                &mut self.settings.lan_dns_enabled,
                                tl(
                                    lang,
                                    "เปิด Nivora DNS Server พอร์ต 53 (สำหรับกรณีตั้ง Primary DNS ที่ Router ขององค์กร)",
                                    "Enable Nivora DNS Server on Port 53 (for Router DHCP Primary DNS)",
                                ),
                            )
                            .changed()
                        {
                            self.draft.lan_dns_enabled = self.settings.lan_dns_enabled;
                            lan_changed = true;
                        }
                        if self.settings.listen_lan && self.snap.dns.is_running() {
                            badge_pill(
                                ui,
                                &format!("DNS :{}", self.snap.dns_port),
                                pal.card_alt,
                                pal.green_fg,
                            );
                        }
                    });
                    if ui
                        .checkbox(
                            &mut self.settings.lan_multi_ports,
                            tl(
                                lang,
                                "เปิดพอร์ตสำรองรายเว็บไซต์อัตโนมัติ (:8441, :8442… สำหรับลิงก์ IP สำรอง)",
                                "Auto-assign backup LAN ports (:8441, :8442…)",
                            ),
                        )
                        .changed()
                    {
                        self.draft.lan_multi_ports = self.settings.lan_multi_ports;
                        lan_changed = true;
                    }
                });
            });
        });

        if let Some(cmd) = tunnel_cmd {
            self.send(cmd);
        }
        if let Some(msg) = copied_msg {
            self.notice = Some((msg, false));
        }
        if convert_to_local {
            for h in &mut self.settings.hosts {
                if h.name != "localhost" && !h.name.to_lowercase().ends_with(".localhost") {
                    let next = netinfo::to_mdns_local_domain(&h.name);
                    if !h.name.eq_ignore_ascii_case(&next) && !h.aliases.contains(&h.name) {
                        h.aliases.push(h.name.clone());
                    }
                    h.name = next;
                }
            }
            self.settings.listen_lan = true;
            self.draft.listen_lan = true;
            lan_changed = true;
            self.notice = Some((
                self.tr(
                    "เปลี่ยนชื่อลิงก์เป็น .local และเปิดแชร์ในวง LAN เรียบร้อยแล้ว!",
                    "Converted domains to .local and enabled LAN sharing!",
                )
                .into(),
                false,
            ));
        }
        if lan_changed {
            self.persist();
            self.restart_apache_if_running();
        }
    }

    // ------------------------------------------------------------ Host Editor Modal (Supports Custom Real SSL)

    fn host_editor(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.host_draft.take() else {
            return;
        };
        let pal = self.pal();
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
            self.tr("✏ แก้ไขลิงก์ / โปรเจกต์เว็บ", "✏ Edit Host / Web Project")
        } else if d.host.is_python() {
            self.tr("🐍 เพิ่มเว็บโปรเจกต์ Python ใหม่", "🐍 New Python Web Project")
        } else {
            self.tr("➕ เพิ่มลิงก์เว็บไซต์ใหม่", "➕ New Website Host")
        };
        let lang = self.settings.lang;

        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tl(lang, "ประเภทโปรเจกต์:", "Project type:")).strong(),
                    );
                    ui.selectable_value(
                        &mut d.host.kind,
                        HostKind::PhpStatic,
                        tl(lang, "🐘 PHP / Static Web", "🐘 PHP / Static"),
                    );
                    ui.selectable_value(
                        &mut d.host.kind,
                        HostKind::Python,
                        RichText::new("🐍 Python Web Project").color(pal.python_fg),
                    );
                });
                ui.separator();

                egui::Grid::new("host_edit")
                    .num_columns(2)
                    .spacing([14.0, 9.0])
                    .show(ui, |ui| {
                        ui.label(tl(lang, "ชื่อลิงก์ (Domain)", "Domain name"));
                        let prev_name = d.host.name.clone();
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.add_enabled(
                                    !is_localhost,
                                    egui::TextEdit::singleline(&mut d.host.name)
                                        .hint_text("เช่น mywebsite.local (ใช้ในวง LAN องค์กรได้ทันที)")
                                        .desired_width(265.0),
                                );
                                if !is_localhost
                                    && ui
                                        .small_button(tl(lang, "⚡ ตั้งเป็น .local", "⚡ Use .local"))
                                        .on_hover_text(tl(
                                            lang,
                                            "แปลงเป็นชื่อโดเมน .local ที่ทุกเครื่องในวง LAN เปิดได้ทันทีโดยไม่ต้องซื้อโดเมน",
                                            "Convert to an mDNS .local domain reachable across your LAN",
                                        ))
                                        .clicked()
                                {
                                    let seed = if d.host.name.trim().is_empty() {
                                        "myproject"
                                    } else {
                                        d.host.name.trim()
                                    };
                                    d.host.name = netinfo::to_mdns_local_domain(seed);
                                    d.host.ssl = true;
                                }
                            });
                            let lower_name = d.host.name.trim().to_lowercase();
                            if lower_name.ends_with(".dev") || lower_name.ends_with(".app") {
                                ui.colored_label(
                                    pal.amber_fg,
                                    tl(
                                        lang,
                                        "⚠ นามสกุล .dev / .app ถูก Google บล็อก SSL ภายในองค์กร (HSTS) — กดปุ่ม '⚡ ตั้งเป็น .local' ด้านบนแทน",
                                        "⚠ .dev / .app is HSTS-preloaded by Google and blocks local SSL — click '⚡ Use .local' instead.",
                                    ),
                                );
                            } else if lower_name.ends_with(".local")
                                && !netinfo::is_single_label_local(&lower_name)
                            {
                                ui.colored_label(
                                    pal.amber_fg,
                                    tl(
                                        lang,
                                        "⚠ โดเมน .local บน Windows ไม่ควรมี www. นำหน้า — กดปุ่ม '⚡ ตั้งเป็น .local' เพื่อแก้เป็นรูปแบบมาตรฐาน",
                                        "⚠ Windows mDNS requires single-label <name>.local (without www.) — click '⚡ Use .local'.",
                                    ),
                                );
                            } else {
                                ui.label(
                                    RichText::new(tl(
                                        lang,
                                        "💡 แนะนำใช้นามสกุล .local (เช่น mywebsite.local) เพื่อใช้งานในวง LAN ขององค์กรได้ฟรีโดยไม่ต้องซื้อโดเมน",
                                        "💡 Tip: Use <project>.local (e.g. mywebsite.local) for free organizational LAN domain access",
                                    ))
                                    .color(pal.muted)
                                    .size(11.5),
                                );
                            }
                        });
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

                        ui.label(tl(lang, "โดเมนสำรอง", "Aliases"));
                        ui.add(
                            egui::TextEdit::singleline(&mut d.aliases)
                                .hint_text("mywebsite.test")
                                .desired_width(340.0),
                        );
                        ui.end_row();

                        ui.label(tl(lang, "โฟลเดอร์โปรเจกต์", "Project folder"));
                        ui.horizontal(|ui| {
                            let mut s = d.host.docroot.display().to_string();
                            if ui
                                .add(egui::TextEdit::singleline(&mut s).desired_width(265.0))
                                .changed()
                            {
                                d.host.docroot = PathBuf::from(s);
                            }
                            if ui.button(tl(lang, "เลือก…", "Browse…")).clicked() {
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

                        if d.host.is_python() {
                            ui.label(tl(lang, "พาธลิงก์ (URL Path)", "URL route path"));
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut d.host.python.mount_path)
                                            .hint_text("/ หรือ /api หรือ /xxxxx")
                                            .desired_width(130.0),
                                    );
                                    ui.label(
                                        RichText::new(tl(
                                            lang,
                                            "('/' = ทั้งโดเมน หรือ '/xxxxx' เฉพาะพาธย่อย)",
                                            "('/' = whole domain, or '/xxxxx' sub-path)",
                                        ))
                                        .color(pal.muted)
                                        .size(11.5),
                                    );
                                });
                                let norm = python::normalize_mount_path(&d.host.python.mount_path);
                                if norm != "/" {
                                    ui.checkbox(
                                        &mut d.host.python.strip_prefix,
                                        format!("Strip '{norm}' prefix before forwarding to Python"),
                                    );
                                }
                            });
                            ui.end_row();

                            ui.label(tl(lang, "เฟรมเวิร์ก / โหมดรัน", "Framework / Mode"));
                            egui::ComboBox::from_id_salt("py_preset")
                                .selected_text(d.host.python.preset.label())
                                .width(340.0)
                                .show_ui(ui, |ui| {
                                    for p in [
                                        PythonPreset::Auto,
                                        PythonPreset::Script,
                                        PythonPreset::Flask,
                                        PythonPreset::FastApi,
                                        PythonPreset::Django,
                                        PythonPreset::Streamlit,
                                        PythonPreset::Custom,
                                    ] {
                                        ui.selectable_value(&mut d.host.python.preset, p, p.label());
                                    }
                                });
                            ui.end_row();

                            ui.label(tl(lang, "ไฟล์เริ่มต้น / คำสั่ง", "Entry / Command"));
                            let hint = match d.host.python.preset {
                                PythonPreset::Auto => "เว้นว่างได้ (ตรวจจับ app.py / run.py / main.py / manage.py)",
                                PythonPreset::Script => "run.py (หรือ server.py)",
                                PythonPreset::FastApi => "main:app หรือ api:app",
                                PythonPreset::Flask => "app.py",
                                PythonPreset::Django => "manage.py",
                                PythonPreset::Streamlit => "app.py",
                                PythonPreset::Custom => "python -m flask --app app.py run หรือ .venv\\Scripts\\activate && python run.py",
                            };
                            ui.add(
                                egui::TextEdit::singleline(&mut d.host.python.entry)
                                    .hint_text(hint)
                                    .desired_width(340.0),
                            );
                            ui.end_row();

                            ui.label(tl(lang, "เวอร์ชัน Python", "Python version"));
                            let venv_detected = python::find_project_venv(&d.host.docroot).is_some();
                            let auto_lbl = if venv_detected {
                                format!("Auto (.venv found / {})", self.settings.default_python)
                            } else {
                                format!("Auto (.venv or Python {})", self.settings.default_python)
                            };
                            let sel_py = if d.host.python.python_version.is_empty() {
                                auto_lbl.clone()
                            } else {
                                d.host.python.python_version.clone()
                            };
                            egui::ComboBox::from_id_salt("host_py_ver")
                                .selected_text(sel_py)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut d.host.python.python_version,
                                        String::new(),
                                        auto_lbl,
                                    );
                                    for s in &self.inv.python {
                                        ui.selectable_value(
                                            &mut d.host.python.python_version,
                                            s.version.clone(),
                                            &s.version,
                                        );
                                    }
                                });
                            ui.end_row();

                            ui.label(tl(lang, "พอร์ตภายใน & ออโต้รัน", "Internal port & Auto-start"));
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut d.host.python.port).range(0..=65535));
                                ui.label(
                                    RichText::new(tl(
                                        lang,
                                        "(0 = แยกพอร์ตอัตโนมัติ :5100+ รันหลายตัวพร้อมกันได้)",
                                        "(0 = Auto-assign unique port :5100+)",
                                    ))
                                    .color(pal.muted)
                                    .size(11.5),
                                );
                                ui.checkbox(
                                    &mut d.host.python.auto_start,
                                    tl(lang, "รันอัตโนมัติพร้อมเซิร์ฟเวอร์", "Auto-start with servers"),
                                );
                            });
                            ui.end_row();
                        } else {
                            ui.label(tl(lang, "เวอร์ชัน PHP", "PHP version"));
                            let sel = if d.host.php.is_empty() {
                                format!("Default ({})", self.settings.default_php)
                            } else {
                                d.host.php.clone()
                            };
                            egui::ComboBox::from_id_salt("host_php")
                                .selected_text(sel)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut d.host.php,
                                        String::new(),
                                        format!("Default ({})", self.settings.default_php),
                                    );
                                    for s in &self.inv.php {
                                        ui.selectable_value(
                                            &mut d.host.php,
                                            s.version.clone(),
                                            &s.version,
                                        );
                                    }
                                });
                            ui.end_row();
                        }

                        ui.label("HTTPS / SSL");
                        ui.vertical(|ui| {
                            ui.checkbox(
                                &mut d.host.ssl,
                                tl(
                                    lang,
                                    "เปิดใช้งาน HTTPS",
                                    "Enable HTTPS",
                                ),
                            );
                            ui.add_enabled(
                                d.host.ssl,
                                egui::Checkbox::new(
                                    &mut d.host.force_https,
                                    tl(
                                        lang,
                                        "บังคับ Redirect HTTP -> HTTPS อัตโนมัติ",
                                        "Redirect HTTP to HTTPS automatically",
                                    ),
                                ),
                            );
                        });
                        ui.end_row();

                        ui.label(tl(lang, "พอร์ต LAN & สถานะ", "LAN Port & Status"));
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut d.host.lan_port).range(0..=65535));
                            ui.label(RichText::new("(0 = Auto :8441+)").color(pal.muted).size(11.5));
                            ui.separator();
                            ui.checkbox(&mut d.host.enabled, tl(lang, "เปิดใช้งาน", "Active"));
                        });
                        ui.end_row();
                    });

                // Optional Custom / Commercial SSL Certificate files (no tokens!)
                egui::CollapsingHeader::new(tl(
                    lang,
                    "🔒 แนบไฟล์ใบรับรอง SSL ขององค์กรเอง (.crt / .key — เว้นว่างได้)",
                    "🔒 Optional Custom SSL Certificate (.crt / .key)",
                ))
                .default_open(!d.host.custom_ssl_cert.as_os_str().is_empty())
                .show(ui, |ui| {
                    egui::Grid::new("custom_ssl_grid")
                        .num_columns(2)
                        .spacing([10.0, 6.0])
                        .show(ui, |ui| {
                            ui.label("SSL Cert (.crt / .pem):");
                            ui.horizontal(|ui| {
                                let mut c_str = d.host.custom_ssl_cert.display().to_string();
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut c_str)
                                            .hint_text(tl(lang, "เว้นว่าง = ใช้ใบรับรองอัตโนมัติของ Nivora", "Empty = Nivora auto-cert"))
                                            .desired_width(220.0),
                                    )
                                    .changed()
                                {
                                    d.host.custom_ssl_cert = PathBuf::from(c_str);
                                }
                                if ui.small_button(tl(lang, "เลือกไฟล์…", "Browse…")).clicked() {
                                    if let Some(p) = rfd::FileDialog::new()
                                        .add_filter("Certificate", &["crt", "pem", "cer"])
                                        .pick_file()
                                    {
                                        d.host.custom_ssl_cert = p;
                                    }
                                }
                                if !d.host.custom_ssl_cert.as_os_str().is_empty()
                                    && ui.small_button("✖").clicked()
                                {
                                    d.host.custom_ssl_cert.clear();
                                    d.host.custom_ssl_key.clear();
                                }
                            });
                            ui.end_row();

                            ui.label("SSL Private Key (.key):");
                            ui.horizontal(|ui| {
                                let mut k_str = d.host.custom_ssl_key.display().to_string();
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut k_str)
                                            .desired_width(220.0),
                                    )
                                    .changed()
                                {
                                    d.host.custom_ssl_key = PathBuf::from(k_str);
                                }
                                if ui.small_button(tl(lang, "เลือกไฟล์…", "Browse…")).clicked() {
                                    if let Some(p) = rfd::FileDialog::new()
                                        .add_filter("Private Key", &["key", "pem"])
                                        .pick_file()
                                    {
                                        d.host.custom_ssl_key = p;
                                    }
                                }
                            });
                            ui.end_row();
                        });
                });

                if d.host.is_python() {
                    egui::CollapsingHeader::new(tl(
                        lang,
                        "📦 ติดตั้งแพ็กเกจ Python (.venv / pip) & ตัวแปร Env",
                        "📦 Python .venv / pip installer & Environment Variables",
                    ))
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut d.pip_packages)
                                    .hint_text("เช่น fastapi uvicorn หรือ flask")
                                    .desired_width(230.0),
                            );
                            let can_setup = !d.host.name.trim().is_empty()
                                && !d.host.docroot.as_os_str().is_empty();
                            if ui
                                .add_enabled(
                                    can_setup,
                                    egui::Button::new(tl(
                                        lang,
                                        "📦 สร้าง .venv & ติดตั้ง",
                                        "📦 Setup .venv & pip install",
                                    )),
                                )
                                .clicked()
                            {
                                let hname = d.host.name.trim().to_lowercase();
                                let _ = sites::create_python_site_folder(&d.host.docroot, &hname);
                                if d.index.is_none()
                                    && !self.settings.hosts.iter().any(|x| x.name == hname)
                                {
                                    let mut temp_host = d.host.clone();
                                    temp_host.name = hname.clone();
                                    self.settings.hosts.push(temp_host);
                                    d.index = Some(self.settings.hosts.len() - 1);
                                    self.persist();
                                }
                                self.send(Cmd::SetupPythonEnv {
                                    host_name: hname,
                                    extra_packages: d.pip_packages.clone(),
                                });
                            }
                        });
                        if python::find_project_venv(&d.host.docroot).is_some() {
                            ui.colored_label(
                                pal.green_fg,
                                tl(
                                    lang,
                                    "✔ พบ .venv ในโปรเจกต์ — Nivora จะรันผ่าน .venv\\Scripts\\python.exe อัตโนมัติ (เทียบเท่า .venv\\Scripts\\activate)",
                                    "✔ Detected .venv — Nivora activates and runs .venv\\Scripts\\python.exe automatically",
                                ),
                            );
                        }
                        if d.host.docroot.join(".deps").is_dir() {
                            ui.colored_label(
                                pal.green_fg,
                                tl(
                                    lang,
                                    "✔ พบโฟลเดอร์ .deps ในโปรเจกต์ — Nivora จะตั้ง PYTHONPATH=.deps ให้อัตโนมัติ",
                                    "✔ Detected .deps folder — Nivora automatically adds it to PYTHONPATH",
                                ),
                            );
                        }
                        ui.add(
                            egui::TextEdit::multiline(&mut d.host.python.env_vars)
                                .hint_text("PYTHONPATH=.deps (หรือ $env:PYTHONPATH = '.deps')\nFLASK_DEBUG=1")
                                .desired_rows(2)
                                .desired_width(f32::INFINITY),
                        );
                    });
                }

                if !d.error.is_empty() {
                    ui.colored_label(pal.red_fg, &d.error);
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let save_btn = egui::Button::new(
                        RichText::new(tl(lang, "💾 บันทึก", "💾 Save"))
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.green_btn);
                    if ui.add(save_btn).clicked() {
                        save = true;
                    }
                    if ui.button(tl(lang, "ยกเลิก", "Cancel")).clicked() {
                        keep = false;
                    }
                });
            });

        if save {
            match self.validate_host(&mut d) {
                Ok(()) => {
                    let folder_res = if d.host.is_python() {
                        sites::create_python_site_folder(&d.host.docroot, &d.host.name)
                    } else {
                        sites::create_site_folder(&d.host.docroot, &d.host.name)
                    };
                    if let Err(e) = folder_res {
                        d.error = format!("Cannot create folder: {e}");
                    } else {
                        let is_py = d.host.is_python();
                        let auto_py = d.host.python.auto_start && d.host.enabled;
                        let wants_local_ca =
                            d.host.ssl && !d.host.has_custom_ssl() && d.host.enabled;
                        let hname = d.host.name.clone();
                        if hname.ends_with(".local") && !self.settings.listen_lan {
                            self.settings.listen_lan = true;
                            self.draft.listen_lan = true;
                        }
                        match d.index {
                            Some(i) => {
                                let prev_name = self.settings.hosts[i].name.clone();
                                if prev_name != hname {
                                    self.send(Cmd::StopPython(prev_name));
                                }
                                self.settings.hosts[i] = d.host.clone();
                            }
                            None => self.settings.hosts.push(d.host.clone()),
                        }
                        self.persist();
                        if wants_local_ca
                            && self.ca_trusted == Some(false)
                            && certs::trust_ca().is_ok()
                        {
                            self.ca_trusted = None;
                        }
                        if self.snap.apache.is_running() {
                            if is_py && auto_py {
                                self.send(Cmd::RestartPython(hname));
                            }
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
        d.host.python.mount_path = python::normalize_mount_path(&d.host.python.mount_path);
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
                        "ไม่ใช่ชื่อโดเมนที่ถูกต้อง (ใช้ได้เฉพาะ a-z, 0-9, '-' และ '.')",
                        "is not a valid host name (letters, digits, '-' and '.').",
                    )
                ));
            }
        }
        if d.host.docroot.as_os_str().is_empty() {
            return Err(self
                .tr("กรุณาเลือกโฟลเดอร์โปรเจกต์", "Choose a project folder.")
                .into());
        }
        let has_crt = !d.host.custom_ssl_cert.as_os_str().is_empty();
        let has_key = !d.host.custom_ssl_key.as_os_str().is_empty();
        if has_crt != has_key {
            return Err(self
                .tr(
                    "หากใช้ไฟล์ใบรับรอง SSL จริง กรุณาเลือกทั้งไฟล์ Certificate (.crt) และ Private Key (.key)",
                    "Please provide both SSL Certificate (.crt) and Private Key (.key), or leave both empty.",
                )
                .into());
        }
        if has_crt && (!d.host.custom_ssl_cert.is_file() || !d.host.custom_ssl_key.is_file()) {
            return Err(self
                .tr("ไม่พบไฟล์ SSL (.crt / .key) ที่ระบุบนดิสก์", "Custom SSL certificate or key file does not exist.")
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
            if d.host.is_python()
                && d.host.python.port != 0
                && other.is_python()
                && other.python.port == d.host.python.port
            {
                return Err(format!(
                    "{} {} ({})",
                    self.tr("พอร์ต Python", "Python port"),
                    d.host.python.port,
                    other.name
                ));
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
        let pal = self.pal();
        let name = self.settings.hosts[i].name.clone();
        let lang = self.settings.lang;
        egui::Window::new(tl(lang, "ยืนยันการลบลิงก์", "Remove host"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(if lang == Lang::Th {
                    format!("ต้องการลบลิงก์ '{name}' ออกจากรายการหรือไม่?\n(ไฟล์ในโฟลเดอร์โปรเจกต์ของคุณจะไม่ถูกลบ)")
                } else {
                    format!("Remove '{name}' from Nivora?\n(Your project files on disk are not deleted.)")
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let del_b = egui::Button::new(
                        RichText::new(tl(lang, "ลบรายการ", "Remove")).color(Color32::WHITE),
                    )
                    .fill(pal.red_btn);
                    if ui.add(del_b).clicked() {
                        let removed = self.settings.hosts.remove(i);
                        self.send(Cmd::StopTunnel(removed.name.clone()));
                        if removed.is_python() {
                            self.send(Cmd::StopPython(removed.name));
                        }
                        self.persist();
                        if self.snap.apache.is_running() {
                            self.send(Cmd::RestartApache);
                        } else {
                            self.send(Cmd::SyncHosts);
                        }
                        self.confirm_delete = None;
                    }
                    if ui.button(tl(lang, "ยกเลิก", "Cancel")).clicked() {
                        self.confirm_delete = None;
                    }
                });
            });
    }

    // ------------------------------------------------------------ 4. Server Versions

    fn versions_tab(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        let pal = self.pal();
        page_header(
            ui,
            pal,
            self.tr("เวอร์ชันโปรแกรม (Server Versions)", "Server Versions"),
            self.tr(
                "เลือกสลับหรือนำเข้าไฟล์อัปเดต (.zip) ของ Apache, PHP, MySQL, Python และ phpMyAdmin",
                "Switch active versions or import new ZIP releases of Apache, PHP, MySQL, Python & phpMyAdmin",
            ),
            |ui| {
                if ui.button("📁 stacks").clicked() {
                    let p = paths::primary_stacks_dir();
                    let _ = std::fs::create_dir_all(&p);
                    open_path(&p);
                }
                if ui.button(tl(lang, "🔄 สแกนใหม่", "🔄 Rescan")).clicked() {
                    self.rescan(ui.ctx());
                }
                if ui
                    .button(tl(lang, "➕ โฟลเดอร์ภายนอก…", "➕ External Folder…"))
                    .clicked()
                {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        if !self.settings.extra_stack_paths.contains(&p) {
                            self.settings.extra_stack_paths.push(p);
                            self.persist();
                            self.rescan(ui.ctx());
                        }
                    }
                }
                if ui
                    .add_enabled(
                        self.import_rx.is_none(),
                        egui::Button::new(
                            RichText::new(tl(lang, "📦 นำเข้าไฟล์ .zip…", "📦 Import .zip…")).strong(),
                        ),
                    )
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
            },
        );

        if self.import_rx.is_some() {
            ui.colored_label(
                pal.amber_fg,
                self.tr(
                    "⏳ กำลังแตกไฟล์และตรวจสอบเวอร์ชัน กรุณารอสักครู่…",
                    "⏳ Extracting archive and detecting version…",
                ),
            );
        }

        let mut restart_apache = false;
        let mut restart_mysql = false;
        let mut changed_python = false;

        egui::ScrollArea::vertical().id_salt("versions").show(ui, |ui| {
            for kind in [Kind::Apache, Kind::Php, Kind::Mysql, Kind::Python] {
                section_card(ui, pal, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(kind.label()).size(16.0).strong().color(pal.text));
                        ui.label(
                            RichText::new(if matches!(kind, Kind::Php | Kind::Python) {
                                tl(lang, "— เวอร์ชันหลัก:", "— Default:")
                            } else {
                                tl(lang, "— เวอร์ชันที่ใช้งาน:", "— Active:")
                            })
                            .color(pal.muted),
                        );
                        let sel: &mut String = match kind {
                            Kind::Apache => &mut self.settings.apache_version,
                            Kind::Php => &mut self.settings.default_php,
                            Kind::Mysql => &mut self.settings.mysql_version,
                            Kind::Python => &mut self.settings.default_python,
                        };
                        let before = sel.clone();
                        egui::ComboBox::from_id_salt(kind.folder())
                            .selected_text(dash_empty(sel))
                            .show_ui(ui, |ui| {
                                for s in self.inv.list(kind) {
                                    ui.selectable_value(sel, s.version.clone(), &s.version);
                                }
                            });
                        if *sel != before {
                            match kind {
                                Kind::Mysql => restart_mysql = true,
                                Kind::Python => changed_python = true,
                                _ => restart_apache = true,
                            }
                        }
                    });
                    ui.separator();

                    let list: Vec<Stack> = self.inv.list(kind).to_vec();
                    if list.is_empty() {
                        ui.colored_label(pal.muted, format!("No {} found.", kind.label()));
                    } else {
                        egui::Grid::new(format!("grid_{}", kind.folder()))
                            .num_columns(3)
                            .striped(true)
                            .spacing([16.0, 7.0])
                            .show(ui, |ui| {
                                for s in &list {
                                    ui.label(RichText::new(&s.version).monospace().strong());
                                    if ui
                                        .link(short_path(&s.path, 54))
                                        .on_hover_text(s.path.display().to_string())
                                        .clicked()
                                    {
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
                                            if ui.small_button("Reset php.ini").clicked() {
                                                match php::write_ini(s, &self.settings) {
                                                    Ok(_) => {
                                                        self.notice = Some((
                                                            format!(
                                                                "php.ini for PHP {} regenerated.",
                                                                s.version
                                                            ),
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
                                                let p =
                                                    mysql::ini_path(s).with_file_name("my.custom.ini");
                                                if !p.exists() {
                                                    let _ =
                                                        std::fs::create_dir_all(p.parent().unwrap());
                                                    let _ = std::fs::write(&p, "[mysqld]\r\n");
                                                }
                                                edit_file(&p);
                                            }
                                        }
                                        Kind::Apache => {
                                            if ui.small_button("httpd.conf").clicked() {
                                                let p = apache::conf_path(s);
                                                if p.exists() {
                                                    edit_file(&p);
                                                }
                                            }
                                        }
                                        Kind::Python => {
                                            ui.label(
                                                RichText::new("python.exe")
                                                    .color(pal.muted)
                                                    .size(12.0),
                                            );
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                    }
                });
                ui.add_space(10.0);
            }

            // phpMyAdmin card
            section_card(ui, pal, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("phpMyAdmin").size(16.0).strong().color(pal.text));
                    match &self.pma_info {
                        Some((_, ver)) => badge_pill(ui, &format!("v{ver}"), pal.card_alt, pal.green_fg),
                        None => badge_pill(
                            ui,
                            tl(lang, "ยังไม่ได้ติดตั้ง", "not installed"),
                            pal.amber_bg,
                            pal.amber_fg,
                        ),
                    }
                    if ui
                        .add_enabled(
                            self.pma_rx.is_none(),
                            egui::Button::new(tl(
                                lang,
                                "📥 ดาวน์โหลด / อัปเดตอัตโนมัติ",
                                "📥 Download / Update",
                            )),
                        )
                        .clicked()
                    {
                        let ctx = ui.ctx().clone();
                        self.start_pma_download(&ctx);
                    }
                    if ui
                        .add_enabled(
                            self.pma_rx.is_none(),
                            egui::Button::new(tl(lang, "📦 นำเข้า .zip…", "📦 Import .zip…")),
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
                if let Some((dir, _)) = &self.pma_info {
                    if ui.link(dir.display().to_string()).clicked() {
                        open_path(dir);
                    }
                }
            });

            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tl(lang, "ดาวน์โหลดทางการ:", "Official downloads:")).color(pal.muted));
                ui.hyperlink_to("Apache Lounge", "https://www.apachelounge.com/download/");
                ui.label("·");
                ui.hyperlink_to("PHP for Windows", "https://windows.php.net/download/");
                ui.label("·");
                ui.hyperlink_to("MySQL Community", "https://dev.mysql.com/downloads/mysql/");
                ui.label("·");
                ui.hyperlink_to("Python", "https://www.python.org/downloads/windows/");
                ui.label("·");
                ui.hyperlink_to(
                    "VC++ Redistributable",
                    "https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist",
                );
            });
        });

        if restart_apache || restart_mysql || changed_python {
            self.draft.apache_version = self.settings.apache_version.clone();
            self.draft.mysql_version = self.settings.mysql_version.clone();
            self.draft.default_php = self.settings.default_php.clone();
            self.draft.default_python = self.settings.default_python.clone();
            self.persist();
            if restart_apache {
                self.restart_apache_if_running();
            }
            if restart_mysql && self.snap.mysql.is_running() {
                self.send(Cmd::RestartMysql);
            }
        }
    }

    // ------------------------------------------------------------ 5. Settings & HTTPS

    fn settings_tab(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        let pal = self.pal();
        let dirty = self.settings_dirty();

        page_header(
            ui,
            pal,
            self.tr("ตั้งค่าระบบ & ใบรับรอง HTTPS", "System Settings & HTTPS"),
            self.tr(
                "กำหนดโทนสีหน้าโปรแกรม พอร์ตเซิร์ฟเวอร์ การรันอัตโนมัติ และรหัสผ่าน MySQL",
                "Configure UI appearance, server ports, auto-start behavior, and MySQL credentials",
            ),
            |ui| {
                if ui
                    .add_enabled(dirty, egui::Button::new(tl(lang, "ยกเลิก", "Revert")))
                    .clicked()
                {
                    self.draft = self.settings.clone();
                }
                let save_btn = egui::Button::new(
                    RichText::new(tl(lang, "💾 บันทึกการตั้งค่า", "💾 Save Settings"))
                        .strong()
                        .color(if dirty { Color32::WHITE } else { pal.muted }),
                )
                .fill(if dirty { pal.green_btn } else { pal.card_alt });
                if ui.add_enabled(dirty, save_btn).clicked() {
                    self.save_settings_draft();
                }
            },
        );

        egui::ScrollArea::vertical().id_salt("settings").show(ui, |ui| {
            // Card 0: Appearance
            section_card(ui, pal, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(tl(lang, "โทนสีหน้าโปรแกรม (Theme):", "Interface Theme:"))
                            .size(15.0)
                            .strong(),
                    );
                    if ui
                        .selectable_label(
                            !self.settings.ui_dark_mode,
                            tl(
                                lang,
                                "☀ โทนสว่าง (Light — ตัวหนังสือเข้มอ่านง่าย)",
                                "☀ Light Mode (High Readability)",
                            ),
                        )
                        .clicked()
                    {
                        self.settings.ui_dark_mode = false;
                        self.draft.ui_dark_mode = false;
                        self.persist();
                    }
                    if ui
                        .selectable_label(
                            self.settings.ui_dark_mode,
                            tl(lang, "🌙 โทนมืด (Dark)", "🌙 Dark Mode"),
                        )
                        .clicked()
                    {
                        self.settings.ui_dark_mode = true;
                        self.draft.ui_dark_mode = true;
                        self.persist();
                    }
                });
            });

            ui.add_space(12.0);

            // Card 1: Ports & Auto-Start
            section_card(ui, pal, |ui| {
                ui.label(
                    RichText::new(tl(lang, "พอร์ตเซิร์ฟเวอร์ & การรันอัตโนมัติ", "Server Ports & Auto-Start"))
                        .size(15.5)
                        .strong(),
                );
                ui.separator();
                egui::Grid::new("settings_grid")
                    .num_columns(2)
                    .spacing([18.0, 9.0])
                    .show(ui, |ui| {
                        ui.label("Apache HTTP / HTTPS");
                        ui.horizontal_wrapped(|ui| {
                            ui.add(egui::DragValue::new(&mut self.draft.http_port).range(1..=65535));
                            ui.label("/");
                            ui.add(egui::DragValue::new(&mut self.draft.https_port).range(1..=65535));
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

                        ui.label("MySQL Port");
                        ui.add(egui::DragValue::new(&mut self.draft.mysql_port).range(1..=65535));
                        ui.end_row();

                        ui.label("PHP Workers & Base Port");
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut self.draft.php_workers).range(1..=32));
                            ui.label("workers @ port");
                            ui.add(
                                egui::DragValue::new(&mut self.draft.php_base_port)
                                    .range(1024..=60000),
                            );
                        });
                        ui.end_row();

                        ui.label("Python & LAN Base Ports");
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Python:");
                            ui.add(
                                egui::DragValue::new(&mut self.draft.python_base_port)
                                    .range(1025..=60000),
                            );
                            ui.separator();
                            ui.label("LAN:");
                            ui.add(
                                egui::DragValue::new(&mut self.draft.lan_port_base)
                                    .range(1025..=60000),
                            );
                            ui.separator();
                            ui.label("DNS:");
                            ui.add(
                                egui::DragValue::new(&mut self.draft.lan_dns_port).range(1..=65535),
                            );
                        });
                        ui.end_row();

                        ui.label("PHP Timezone");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.draft.php_timezone)
                                .hint_text("Asia/Bangkok")
                                .desired_width(200.0),
                        );
                        ui.end_row();

                        ui.label(tl(lang, "โฟลเดอร์เก็บเว็บหลัก (htdocs)", "Sites root folder"));
                        ui.horizontal(|ui| {
                            let mut s = self.draft.sites_root.display().to_string();
                            if ui
                                .add(egui::TextEdit::singleline(&mut s).desired_width(300.0))
                                .changed()
                            {
                                self.draft.sites_root = PathBuf::from(s);
                            }
                            if ui.button(tl(lang, "เลือก…", "Browse…")).clicked() {
                                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                                    self.draft.sites_root = p;
                                }
                            }
                        });
                        ui.end_row();

                        ui.label("Windows hosts");
                        ui.checkbox(
                            &mut self.draft.manage_hosts_file,
                            tl(
                                lang,
                                "ซิงก์ชื่อลิงก์ลงไฟล์ hosts ของเครื่องเซิร์ฟเวอร์อัตโนมัติเมื่อมีสิทธิ์",
                                "Sync host names to local Windows hosts file when writable",
                            ),
                        );
                        ui.end_row();

                        ui.label("Auto-Start");
                        ui.checkbox(
                            &mut self.draft.start_on_launch,
                            tl(
                                lang,
                                "สั่งรัน Apache + MySQL + โปรเจกต์ Python ทันทีเมื่อเปิดโปรแกรม",
                                "Start Apache, MySQL, and auto-start Python projects when Nivora opens",
                            ),
                        );
                        ui.end_row();
                    });
            });

            ui.add_space(12.0);

            // Card 2: Local HTTPS Certificate Authority
            section_card(ui, pal, |ui| {
                ui.label(
                    RichText::new("HTTPS (Local SSL Certificate Authority)")
                        .size(15.5)
                        .strong(),
                );
                ui.separator();
                let trusted = self.ca_trusted.unwrap_or(false);
                ui.horizontal_wrapped(|ui| {
                    ui.label(tl(lang, "สถานะใบรับรอง Root CA บนเครื่องนี้:", "Local Root CA status:"));
                    if !certs::ca_exists() {
                        ui.colored_label(pal.muted, tl(lang, "ยังไม่ถูกสร้าง", "not created yet"));
                    } else if trusted {
                        ui.colored_label(
                            pal.green_fg,
                            tl(lang, "✔ เชื่อถือแล้ว (ปลอดภัย 🔒)", "✔ Trusted by Windows"),
                        );
                    } else {
                        ui.colored_label(
                            pal.amber_fg,
                            tl(lang, "⚠ ยังไม่ได้กดเชื่อถือ", "⚠ Not trusted yet"),
                        );
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(tl(lang, "🔒 เชื่อถือใบรับรองในเครื่องนี้", "🔒 Trust Certificate"))
                        .clicked()
                    {
                        match certs::trust_ca() {
                            Ok(_) => {
                                self.notice = Some((
                                    tl(
                                        lang,
                                        "ติดตั้งใบรับรองสำเร็จ! ปิดแล้วเปิดเบราว์เซอร์ใหม่ 1 ครั้ง",
                                        "Certificate trusted. Restart your browser once.",
                                    )
                                    .into(),
                                    false,
                                ));
                            }
                            Err(e) => self.notice = Some((format!("{e:#}"), true)),
                        }
                        self.ca_trusted = None;
                    }
                    if ui
                        .button(tl(lang, "🔄 ออกใบรับรองใหม่ทั้งหมด", "🔄 Regenerate CA & Certs"))
                        .clicked()
                    {
                        match certs::regenerate_ca() {
                            Ok(_) => {
                                self.restart_apache_if_running();
                            }
                            Err(e) => self.notice = Some((format!("{e:#}"), true)),
                        }
                        self.ca_trusted = None;
                    }
                    if ui
                        .button(tl(lang, "📁 โฟลเดอร์ใบรับรอง", "📁 Certificates Folder"))
                        .clicked()
                    {
                        open_path(paths::certs_dir());
                    }
                });
            });

            ui.add_space(12.0);

            // Card 3: MySQL & phpMyAdmin
            section_card(ui, pal, |ui| {
                ui.label(RichText::new("MySQL & phpMyAdmin").size(15.5).strong());
                ui.separator();
                if ui
                    .checkbox(
                        &mut self.settings.pma_auto_login,
                        tl(
                            lang,
                            "เข้าสู่ระบบ phpMyAdmin อัตโนมัติด้วยผู้ใช้ root",
                            "Log into phpMyAdmin automatically as root",
                        ),
                    )
                    .changed()
                {
                    self.draft.pma_auto_login = self.settings.pma_auto_login;
                    self.persist();
                    if let Some((dir, _)) = &self.pma_info {
                        let _ = phpmyadmin::configure(dir, &self.settings);
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!(
                        "{}: {}",
                        tl(lang, "รหัสผ่าน root ปัจจุบัน", "Current root password"),
                        mask(&self.settings.mysql_root_password, self.pw_show)
                    ));
                    ui.checkbox(&mut self.pw_show, tl(lang, "แสดง", "show"));
                    ui.separator();
                    ui.add(
                        egui::TextEdit::singleline(&mut self.pw_new)
                            .hint_text(tl(lang, "รหัสผ่านใหม่…", "New password…"))
                            .password(!self.pw_show)
                            .desired_width(160.0),
                    );
                    let ok = self.snap.mysql.is_running() && !self.pw_new.is_empty();
                    if ui
                        .add_enabled(ok, egui::Button::new(tl(lang, "เปลี่ยนรหัสผ่าน", "Change")))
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
                });
            });

            ui.add_space(12.0);

            // Card 4: Credits
            section_card(ui, pal, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("⚡ Nivora v{}", env!("CARGO_PKG_VERSION"))).strong(),
                    );
                    ui.label("—");
                    ui.label(tl(lang, "ริเริ่มและพัฒนาโดย", "Originally created by"));
                    ui.hyperlink_to(
                        RichText::new("i7anStudio").strong().color(pal.accent),
                        "https://github.com/i7anStudio",
                    );
                    ui.label("·");
                    ui.hyperlink_to("GitHub Repository", "https://github.com/i7anStudio/nivora");
                    ui.label("·");
                    if ui.link(paths::data_dir().display().to_string()).clicked() {
                        open_path(paths::data_dir());
                    }
                });
                ui.label(
                    RichText::new(tl(
                        lang,
                        "ซอฟต์แวร์โอเพนซอร์สภายใต้สัญญาอนุญาต MIT License — สงวนสิทธิ์การอ้างอิงผู้ริเริ่มโปรเจกต์ i7anStudio",
                        "Open-source under the MIT License — original creator attribution (Copyright © i7anStudio).",
                    ))
                    .color(pal.muted)
                    .size(12.0),
                );
            });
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
            || a.python_base_port != b.python_base_port
            || a.php_timezone != b.php_timezone
            || a.sites_root != b.sites_root
            || a.listen_lan != b.listen_lan
            || a.lan_default_host != b.lan_default_host
            || a.lan_multi_ports != b.lan_multi_ports
            || a.lan_port_base != b.lan_port_base
            || a.lan_dns_enabled != b.lan_dns_enabled
            || a.lan_dns_port != b.lan_dns_port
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
            || d.python_base_port != s.python_base_port
            || d.php_timezone != s.php_timezone
            || d.listen_lan != s.listen_lan
            || d.lan_default_host != s.lan_default_host
            || d.lan_multi_ports != s.lan_multi_ports
            || d.lan_port_base != s.lan_port_base
            || d.lan_dns_enabled != s.lan_dns_enabled
            || d.lan_dns_port != s.lan_dns_port;
        let mysql_change = d.mysql_port != s.mysql_port || d.listen_lan != s.listen_lan;
        let tz_change = d.php_timezone != s.php_timezone;
        s.http_port = d.http_port;
        s.https_port = d.https_port;
        s.mysql_port = d.mysql_port;
        s.php_base_port = d.php_base_port;
        s.php_workers = d.php_workers;
        s.python_base_port = d.python_base_port;
        s.php_timezone = d.php_timezone.trim().to_string();
        s.sites_root = d.sites_root.clone();
        s.listen_lan = d.listen_lan;
        s.lan_default_host = d.lan_default_host.clone();
        s.lan_multi_ports = d.lan_multi_ports;
        s.lan_port_base = d.lan_port_base;
        s.lan_dns_enabled = d.lan_dns_enabled;
        s.lan_dns_port = d.lan_dns_port;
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
        self.notice = Some((
            self.tr("บันทึกการตั้งค่าเรียบร้อยแล้ว", "Settings saved.").into(),
            false,
        ));
    }

    // ------------------------------------------------------------ 6. System Logs

    fn log_files(&self) -> Vec<(String, Option<PathBuf>)> {
        let mut v: Vec<(String, Option<PathBuf>)> = vec![
            ("Nivora activity".into(), None),
            ("Apache error log".into(), Some(apache::error_log())),
            ("Apache access log".into(), Some(apache::access_log())),
        ];
        for h in self.settings.hosts.iter().filter(|h| h.is_python()) {
            v.push((
                format!("Python ({}) log", h.name),
                Some(python::log_path(&h.name)),
            ));
        }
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
        let pal = self.pal();
        let files = self.log_files();
        if self.log_choice >= files.len() {
            self.log_choice = 0;
        }
        let mut force = false;
        page_header(
            ui,
            pal,
            self.tr("บันทึกล็อกระบบ (System Logs)", "System Logs"),
            self.tr(
                "ตรวจสอบบันทึกเหตุการณ์ของ Apache, PHP, MySQL และคอนโซลของโปรเจกต์ Python",
                "Inspect live activity logs for Apache, PHP, MySQL, and managed Python apps",
            ),
            |ui| {
                if let Some(p) = &files[self.log_choice].1 {
                    if ui.button("Clear").clicked() {
                        let _ = std::fs::write(p, "");
                        force = true;
                    }
                    if ui.button("Notepad").clicked() {
                        edit_file(p);
                    }
                } else if ui.button("Clear").clicked() {
                    self.shared.lock().unwrap().log.clear();
                    force = true;
                }
                if ui.button("🔄 Refresh").clicked() {
                    force = true;
                }
                let before = self.log_choice;
                egui::ComboBox::from_id_salt("log_choice")
                    .width(230.0)
                    .selected_text(files[self.log_choice].0.clone())
                    .show_ui(ui, |ui| {
                        for (i, (name, _)) in files.iter().enumerate() {
                            ui.selectable_value(&mut self.log_choice, i, name);
                        }
                    });
                if before != self.log_choice {
                    force = true;
                }
            },
        );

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

        section_card(ui, pal, |ui| {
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
        });
        ui.ctx().request_repaint_after(Duration::from_millis(1500));
    }

    // ------------------------------------------------------------ Compact Bottom Bar

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        let pal = self.pal();
        ui.horizontal(|ui| {
            dot(ui, state_color(&self.snap.apache, pal));
            ui.label(RichText::new("Apache").size(12.5).color(pal.text));
            ui.add_space(4.0);
            dot(ui, state_color(&self.snap.mysql, pal));
            ui.label(RichText::new("MySQL").size(12.5).color(pal.text));
            let py_count = self
                .snap
                .python_apps
                .values()
                .filter(|p| p.state.is_running())
                .count();
            if py_count > 0 || self.settings.hosts.iter().any(|h| h.is_python()) {
                ui.add_space(4.0);
                dot(ui, if py_count > 0 { pal.green_fg } else { pal.muted });
                ui.label(
                    RichText::new(format!("Python ({py_count})"))
                        .size(12.5)
                        .color(pal.text),
                );
            }
            if self.settings.listen_lan && self.settings.lan_dns_enabled {
                ui.add_space(4.0);
                dot(ui, state_color(&self.snap.dns, pal));
                ui.label(RichText::new("DNS").size(12.5).color(pal.text));
            }
            ui.separator();
            let last = self
                .shared
                .lock()
                .unwrap()
                .log
                .back()
                .cloned()
                .unwrap_or_default();
            ui.label(RichText::new(last).color(pal.muted).size(12.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let drawer_lbl = if self.show_activity {
                    self.tr("▼ ซ่อนกิจกรรม", "▼ Hide Activity")
                } else {
                    self.tr("▲ ดูกิจกรรมล่าสุด", "▲ Activity")
                };
                ui.toggle_value(&mut self.show_activity, RichText::new(drawer_lbl).size(12.0));
            });
        });
        if self.show_activity && self.tab != Tab::Logs {
            ui.separator();
            let lines: Vec<String> = {
                let s = self.shared.lock().unwrap();
                s.log.iter().rev().take(40).rev().cloned().collect()
            };
            egui::ScrollArea::vertical()
                .id_salt("activity")
                .max_height(95.0)
                .stick_to_bottom(true)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for l in lines {
                        let color = if l.contains("ERROR") {
                            pal.red_fg
                        } else if l.contains("WARNING") || l.contains("NOTE") {
                            pal.amber_fg
                        } else {
                            pal.muted
                        };
                        ui.label(RichText::new(l).monospace().size(11.5).color(color));
                    }
                });
        }
    }

    fn databases_tab(&mut self, ui: &mut egui::Ui) {
        let lang = self.settings.lang;
        let pal = self.pal();
        let my_running = self.snap.mysql.is_running();

        page_header(
            ui,
            pal,
            self.tr("จัดการฐานข้อมูล (MySQL Databases)", "MySQL Databases"),
            self.tr(
                "สร้าง ลบ สำรองข้อมูล (.sql) นำเข้าไฟล์ SQL กำหนดสิทธิ์ผู้ใช้ และเปิด phpMyAdmin",
                "Create, drop, export (.sql), import SQL dumps, manage DB users, and launch phpMyAdmin",
            ),
            |ui| {
                if ui
                    .add_enabled(
                        my_running,
                        egui::Button::new(tl(lang, "🔄 รีเฟรช", "🔄 Refresh")),
                    )
                    .clicked()
                {
                    self.send(Cmd::ListDatabases);
                }
                if ui
                    .add_enabled(
                        my_running,
                        egui::Button::new(
                            RichText::new(tl(lang, "➕ สร้างฐานข้อมูลใหม่", "➕ New Database")).strong(),
                        ),
                    )
                    .clicked()
                {
                    self.create_db_open = true;
                }
                let ctx = ui.ctx().clone();
                if ui.button(tl(lang, "🗄 เปิด phpMyAdmin", "🗄 Open phpMyAdmin")).clicked() {
                    self.open_phpmyadmin(&ctx);
                }
            },
        );

        egui::ScrollArea::vertical().id_salt("db_scroll").show(ui, |ui| {
            if !my_running {
                section_card(ui, pal, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(tl(
                                lang,
                                "MySQL ยังไม่ได้ทำงาน — กดปุ่มเพื่อเริ่มรัน MySQL ก่อนจัดการฐานข้อมูล",
                                "MySQL is currently stopped — start MySQL to manage databases.",
                            ))
                            .color(pal.muted),
                        );
                        let start_b = egui::Button::new(
                            RichText::new(tl(lang, "▶ เริ่มรัน MySQL", "▶ Start MySQL"))
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.green_btn);
                        if ui
                            .add_enabled(!self.snap.mysql.is_active(), start_b)
                            .clicked()
                        {
                            self.send(Cmd::StartMysql);
                        }
                    });
                });
                return;
            }

            let mut drop_req: Option<String> = None;
            let mut export_req: Option<String> = None;
            let mut import_req: Option<String> = None;

            section_card(ui, pal, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} 127.0.0.1:{}  (user: root)",
                            tl(lang, "เชื่อมต่อ:", "Connected:"),
                            self.settings.mysql_port
                        ))
                        .monospace()
                        .color(pal.green_fg),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.checkbox(
                            &mut self.show_system_dbs,
                            tl(lang, "แสดงฐานข้อมูลระบบ", "Show system schemas"),
                        );
                    });
                });
                ui.separator();

                let visible_dbs: Vec<mysql::DbInfo> = self
                    .snap
                    .databases
                    .iter()
                    .filter(|d| self.show_system_dbs || !mysql::is_system_db(&d.name))
                    .cloned()
                    .collect();

                if visible_dbs.is_empty() {
                    ui.label(
                        RichText::new(tl(
                            lang,
                            "ยังไม่มีฐานข้อมูลของผู้ใช้ — กด '➕ สร้างฐานข้อมูลใหม่' เพื่อเริ่มต้น",
                            "No user databases yet — click '➕ New Database' to create one.",
                        ))
                        .color(pal.muted),
                    );
                } else {
                    egui::ScrollArea::horizontal().id_salt("db_table_h").show(ui, |ui| {
                        egui::Grid::new("db_grid")
                            .num_columns(4)
                            .striped(true)
                            .spacing([20.0, 10.0])
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(tl(lang, "ชื่อฐานข้อมูล", "Database"))
                                        .strong()
                                        .color(pal.muted),
                                );
                                ui.label(
                                    RichText::new(tl(lang, "จำนวนตาราง", "Tables"))
                                        .strong()
                                        .color(pal.muted),
                                );
                                ui.label(
                                    RichText::new(tl(lang, "ขนาด (MB)", "Size"))
                                        .strong()
                                        .color(pal.muted),
                                );
                                ui.label(
                                    RichText::new(tl(lang, "จัดการ", "Actions"))
                                        .strong()
                                        .color(pal.muted),
                                );
                                ui.end_row();

                                for db in &visible_dbs {
                                    let is_sys = mysql::is_system_db(&db.name);
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(&db.name).strong().color(pal.text));
                                        if is_sys {
                                            badge_pill(ui, "system", pal.card_alt, pal.muted);
                                        }
                                    });
                                    ui.label(db.tables.to_string());
                                    ui.label(format!("{:.2} MB", db.size_mb));
                                    ui.horizontal(|ui| {
                                        if ui
                                            .small_button(tl(lang, "📤 Export .sql", "📤 Export .sql"))
                                            .clicked()
                                        {
                                            export_req = Some(db.name.clone());
                                        }
                                        if !is_sys {
                                            if ui
                                                .small_button(tl(lang, "📥 Import .sql", "📥 Import .sql"))
                                                .clicked()
                                            {
                                                import_req = Some(db.name.clone());
                                            }
                                            if ui.small_button("🗑").clicked() {
                                                drop_req = Some(db.name.clone());
                                            }
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                    });
                }
            });

            if let Some(name) = export_req {
                if let Some(dest) = rfd::FileDialog::new()
                    .set_file_name(format!("{name}.sql"))
                    .add_filter("SQL dump", &["sql"])
                    .save_file()
                {
                    self.send(Cmd::ExportDatabase { name, dest });
                }
            }
            if let Some(name) = import_req {
                if let Some(src) = rfd::FileDialog::new()
                    .add_filter("SQL file", &["sql"])
                    .pick_file()
                {
                    self.send(Cmd::ImportSql { name, src });
                }
            }
            if let Some(name) = drop_req {
                self.confirm_drop_db = Some(name);
            }
        });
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
        let pal = self.pal();
        let lang = self.settings.lang;
        let mut close = false;
        let mut open_pma = false;
        egui::Window::new(tl(
            lang,
            "➕ สร้างฐานข้อมูลใหม่ (MySQL)",
            "➕ Create New Database (MySQL)",
        ))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label(tl(
                lang,
                "ตั้งชื่อฐานข้อมูล (a-z, 0-9, _) ระบบจะสร้างด้วย utf8mb4_unicode_ci:",
                "Database name (letters, digits, _), created with utf8mb4_unicode_ci:",
            ));
            ui.add(
                egui::TextEdit::singleline(&mut self.new_db_name)
                    .hint_text("myproject_db")
                    .desired_width(300.0),
            );
            ui.add_space(6.0);
            ui.checkbox(
                &mut self.new_db_create_user,
                tl(
                    lang,
                    "สร้างผู้ใช้เฉพาะสำหรับฐานข้อมูลนี้ (ทางเลือก)",
                    "Create a dedicated MySQL user for this database (optional)",
                ),
            );
            if self.new_db_create_user {
                egui::Grid::new("new_db_user_grid")
                    .num_columns(2)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(tl(lang, "ชื่อผู้ใช้ (Username):", "Username:"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_db_user)
                                .hint_text("myproject_user")
                                .desired_width(200.0),
                        );
                        ui.end_row();
                        ui.label(tl(lang, "รหัสผ่าน (Password):", "Password:"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_db_pass)
                                .password(true)
                                .desired_width(200.0),
                        );
                        ui.end_row();
                    });
            }
            ui.add_space(6.0);
            let clean: String = self
                .new_db_name
                .trim()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            let clean_user: String = self
                .new_db_user
                .trim()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            let user_valid = !self.new_db_create_user
                || (!clean_user.is_empty() && !clean_user.eq_ignore_ascii_case("root"));
            ui.horizontal(|ui| {
                let create_b = egui::Button::new(
                    RichText::new(tl(lang, "✔ สร้างฐานข้อมูล", "✔ Create"))
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.green_btn);
                if ui
                    .add_enabled(!clean.is_empty() && user_valid, create_b)
                    .clicked()
                {
                    let user = if self.new_db_create_user {
                        Some((clean_user, self.new_db_pass.clone()))
                    } else {
                        None
                    };
                    self.send(Cmd::CreateDatabase {
                        name: clean.clone(),
                        user,
                    });
                    self.new_db_name.clear();
                    self.new_db_user.clear();
                    self.new_db_pass.clear();
                    self.new_db_create_user = false;
                    close = true;
                }
                if ui
                    .button(tl(lang, "🗄 เปิด phpMyAdmin", "🗄 Open phpMyAdmin"))
                    .clicked()
                {
                    open_pma = true;
                    close = true;
                }
                if ui.button(tl(lang, "ปิด", "Cancel")).clicked() {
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

    fn drop_db_dialog(&mut self, ctx: &egui::Context) {
        let Some(name) = self.confirm_drop_db.clone() else {
            return;
        };
        let pal = self.pal();
        let lang = self.settings.lang;
        egui::Window::new(tl(lang, "ยืนยันการลบฐานข้อมูล", "Drop database"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(if lang == Lang::Th {
                    format!("ต้องการลบฐานข้อมูล '{name}' และตารางทั้งหมดภายในหรือไม่?\n(การลบนี้ไม่สามารถย้อนกลับได้)")
                } else {
                    format!("Permanently drop database '{name}' and all its tables?\n(This cannot be undone.)")
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let del_b = egui::Button::new(
                        RichText::new(tl(lang, "🗑 ยืนยันการลบ", "🗑 Drop Database"))
                            .color(Color32::WHITE),
                    )
                    .fill(pal.red_btn);
                    if ui.add(del_b).clicked() {
                        self.send(Cmd::DropDatabase { name });
                        self.confirm_drop_db = None;
                    }
                    if ui.button(tl(lang, "ยกเลิก", "Cancel")).clicked() {
                        self.confirm_drop_db = None;
                    }
                });
            });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.applied_dark != Some(self.settings.ui_dark_mode) {
            apply_theme(ctx, self.settings.ui_dark_mode);
            self.applied_dark = Some(self.settings.ui_dark_mode);
        }

        self.poll_background(ctx);
        self.take_snapshot();

        if ctx.input(|i| i.viewport().close_requested()) {
            self.shutdown();
            return;
        }

        let pal = self.pal();

        egui::SidePanel::left("nivora_sidebar")
            .resizable(false)
            .exact_width(226.0)
            .frame(
                egui::Frame::new()
                    .fill(pal.sidebar)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .inner_margin(Margin::symmetric(12, 8)),
            )
            .show(ctx, |ui| self.sidebar(ui));

        egui::TopBottomPanel::bottom("nivora_bottom")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(pal.sidebar)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .inner_margin(Margin::symmetric(14, 5)),
            )
            .show(ctx, |ui| self.bottom_bar(ui));

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(pal.canvas)
                    .inner_margin(Margin::symmetric(20, 16)),
            )
            .show(ctx, |ui| {
                if let Some((msg, is_err)) = self.notice.clone() {
                    let (bg, fg) = if is_err {
                        if self.settings.ui_dark_mode {
                            (Color32::from_rgb(64, 22, 30), pal.red_fg)
                        } else {
                            (Color32::from_rgb(254, 226, 226), pal.red_fg)
                        }
                    } else if self.settings.ui_dark_mode {
                        (Color32::from_rgb(16, 52, 42), pal.green_fg)
                    } else {
                        (Color32::from_rgb(220, 252, 231), pal.green_fg)
                    };
                    egui::Frame::new()
                        .fill(bg)
                        .stroke(Stroke::new(1.0_f32, fg.gamma_multiply(0.5)))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(msg).strong().color(fg));
                                if ui.small_button("✖").clicked() {
                                    self.notice = None;
                                }
                            });
                        });
                    ui.add_space(10.0);
                }

                match self.tab {
                    Tab::Dashboard => self.dashboard(ui),
                    Tab::Hosts => self.hosts_tab(ui),
                    Tab::Lan => self.lan_tab(ui),
                    Tab::Databases => self.databases_tab(ui),
                    Tab::Versions => self.versions_tab(ui),
                    Tab::Settings => self.settings_tab(ui),
                    Tab::Logs => self.logs_tab(ui),
                }
            });

        self.host_editor(ctx);
        self.delete_dialog(ctx);
        self.create_db_dialog(ctx);
        self.drop_db_dialog(ctx);

        if self.is_busy() {
            ctx.request_repaint_after(Duration::from_millis(200));
        } else {
            ctx.request_repaint_after(Duration::from_secs(2));
        }
    }
}

// ---------------------------------------------------------------- UI Building Blocks

fn tl<'a>(lang: Lang, th: &'a str, en: &'a str) -> &'a str {
    match lang {
        Lang::Th => th,
        Lang::En => en,
    }
}

/// Non-overlapping two-row page header: Title + Action Buttons on Row 1, full-width Subtitle on Row 2.
fn page_header(
    ui: &mut egui::Ui,
    pal: Palette,
    title: &str,
    subtitle: &str,
    right_actions: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(title).size(20.0).strong().color(pal.text));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right_actions);
    });
    ui.label(RichText::new(subtitle).size(12.5).color(pal.muted));
    ui.add_space(12.0);
}

fn section_card(ui: &mut egui::Ui, pal: Palette, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(pal.card)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(15, 13))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
}

fn service_card(
    ui: &mut egui::Ui,
    pal: Palette,
    title: &str,
    state: &State,
    lang: Lang,
    body: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::new()
        .fill(pal.card)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                dot(ui, state_color(state, pal));
                ui.label(RichText::new(title).size(15.5).strong().color(pal.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    badge_pill(
                        ui,
                        state_text(state, lang),
                        pal.card_alt,
                        state_color(state, pal),
                    );
                });
            });
            ui.separator();
            body(ui);
        });
}

/// Non-overlapping 2-column Grid for card properties (never collides regardless of window width!).
fn kv_grid(ui: &mut egui::Ui, pal: Palette, id: &str, rows: &[(&str, String)]) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([14.0, 5.0])
        .min_col_width(95.0)
        .show(ui, |ui| {
            for (k, v) in rows {
                ui.label(RichText::new(*k).size(12.5).color(pal.muted));
                ui.label(RichText::new(v).size(12.5).monospace().strong().color(pal.text));
                ui.end_row();
            }
        });
}

fn badge_pill(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, fg.gamma_multiply(0.35)))
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(fg));
        });
}

fn short_path(p: &Path, max_chars: usize) -> String {
    let s = p.display().to_string();
    let count = s.chars().count();
    if count <= max_chars {
        return s;
    }
    let tail: String = s
        .chars()
        .rev()
        .take(max_chars.saturating_sub(2))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("…{tail}")
}

fn dash_empty(s: &str) -> String {
    if s.trim().is_empty() {
        "—".into()
    } else {
        s.to_string()
    }
}

fn dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 5.0, color);
}

fn state_color(s: &State, pal: Palette) -> Color32 {
    match s {
        State::Running => pal.green_fg,
        State::Starting | State::Stopping => pal.amber_fg,
        State::Stopped => pal.muted,
        State::Error(_) => pal.red_fg,
    }
}

fn state_text(s: &State, lang: Lang) -> &'static str {
    match (s, lang) {
        (State::Running, Lang::Th) => "กำลังทำงาน",
        (State::Starting, Lang::Th) => "กำลังเริ่ม…",
        (State::Stopping, Lang::Th) => "กำลังหยุด…",
        (State::Stopped, Lang::Th) => "หยุดทำงาน",
        (State::Error(_), Lang::Th) => "ผิดพลาด",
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

fn setup_fonts(ctx: &egui::Context) {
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
}

/// Lock `egui::Theme` (preventing Windows OS theme events from desynchronizing text & panel fills)
/// and apply matching high-contrast Light or Dark visuals.
fn apply_theme(ctx: &egui::Context, dark: bool) {
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });

    let pal = if dark { Palette::dark() } else { Palette::light() };
    let mut vis = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    vis.panel_fill = pal.canvas;
    vis.window_fill = pal.card;
    vis.window_stroke = Stroke::new(1.0_f32, pal.border);
    vis.extreme_bg_color = if dark {
        Color32::from_rgb(9, 14, 26)
    } else {
        Color32::from_rgb(255, 255, 255)
    };
    vis.faint_bg_color = pal.card_alt;
    vis.hyperlink_color = pal.accent;

    vis.widgets.noninteractive.bg_fill = pal.card;
    vis.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    vis.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text);

    if dark {
        vis.widgets.inactive.bg_fill = Color32::from_rgb(31, 45, 72);
        vis.widgets.inactive.weak_bg_fill = Color32::from_rgb(28, 41, 66);
        vis.widgets.hovered.bg_fill = Color32::from_rgb(44, 64, 98);
    } else {
        vis.widgets.inactive.bg_fill = Color32::from_rgb(236, 241, 248);
        vis.widgets.inactive.weak_bg_fill = Color32::from_rgb(240, 244, 250);
        vis.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(198, 210, 226));
        vis.widgets.hovered.bg_fill = Color32::from_rgb(222, 232, 245);
        vis.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.accent);
    }
    vis.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.text);
    vis.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, pal.text);
    vis.widgets.active.bg_fill = pal.nav_active_bg;
    vis.widgets.active.fg_stroke = Stroke::new(1.0_f32, pal.nav_active_fg);

    vis.widgets.inactive.corner_radius = CornerRadius::same(7);
    vis.widgets.hovered.corner_radius = CornerRadius::same(7);
    vis.widgets.active.corner_radius = CornerRadius::same(7);
    vis.window_corner_radius = CornerRadius::same(12);
    ctx.set_visuals(vis);

    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(9.0, 7.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.5);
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
        let cpu_only: Vec<wgpu::Adapter> = adapters
            .into_iter()
            .filter(|a| a.get_info().device_type == wgpu::DeviceType::Cpu)
            .collect();
        if !cpu_only.is_empty() {
            let selector = setup.native_adapter_selector.as_ref().unwrap();
            let chosen = selector(&cpu_only, None).expect("WARP CPU adapter should be accepted");
            let desc = (setup.device_descriptor)(&chosen);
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
