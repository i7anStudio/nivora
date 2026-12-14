//! The service supervisor: a background thread that owns all server processes
//! (Apache, PHP FastCGI pools, MySQL, and managed Python web apps).

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;

use crate::apache::{self, PoolPlan};
use crate::config::{Host, Settings, LAN_PORTAL_HOST};
use crate::process::{hidden, port_bound_loopback, port_free, port_open, run_capture, tail_file, Job};
use crate::stacks::{Inventory, Kind, Stack};
use crate::{
    certs, dns, hostsfile, lan_portal, mdns, mysql, netinfo, paths, php, phpmyadmin, python, sites,
    tunnel,
};

pub enum Cmd {
    Update(Box<Settings>, Box<Inventory>),
    StartAll,
    StopAll,
    RestartAll,
    StartApache,
    StopApache,
    RestartApache,
    StartMysql,
    StopMysql,
    RestartMysql,
    StartPython(String),
    StopPython(String),
    RestartPython(String),
    StartTunnel(String),
    StopTunnel(String),
    SetupPythonEnv {
        host_name: String,
        extra_packages: String,
    },
    ChangeMysqlPassword {
        old: String,
        new: String,
    },
    ListDatabases,
    CreateDatabase {
        name: String,
        /// Optional dedicated `(user, password)` granted ALL PRIVILEGES on the new database.
        user: Option<(String, String)>,
    },
    DropDatabase {
        name: String,
    },
    ExportDatabase {
        name: String,
        dest: PathBuf,
    },
    ImportSql {
        name: String,
        src: PathBuf,
    },
    SyncHosts,
    /// Stop everything and exit the thread; the sender is notified when done.
    Shutdown(Sender<()>),
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum State {
    #[default]
    Stopped,
    Starting,
    Running,
    Stopping,
    Error(String),
}

impl State {
    pub fn is_running(&self) -> bool {
        matches!(self, State::Running)
    }
    pub fn is_active(&self) -> bool {
        matches!(self, State::Running | State::Starting | State::Stopping)
    }
}

#[derive(Clone, Debug)]
pub struct PoolInfo {
    pub version: String,
    pub ports: Vec<u16>,
    pub alive: usize,
}

#[derive(Clone, Debug)]
pub struct PythonInfo {
    pub state: State,
    pub port: u16,
}

#[derive(Clone, Debug)]
pub struct TunnelInfo {
    pub state: State,
    pub url: String,
}

/// One-shot results the worker reports back to the UI (drained every frame).
#[derive(Clone, Debug)]
pub enum UiEvent {
    Notice { msg: String, error: bool },
    /// MySQL root password was changed successfully; the UI must persist it.
    MysqlPasswordChanged(String),
}

#[derive(Default)]
pub struct Shared {
    pub apache: State,
    pub mysql: State,
    pub mdns: State,
    pub dns: State,
    pub dns_port: u16,
    pub apache_version: Option<String>,
    pub mysql_version: Option<String>,
    pub pools: Vec<PoolInfo>,
    pub python_apps: HashMap<String, PythonInfo>,
    pub tunnels: HashMap<String, TunnelInfo>,
    pub databases: Vec<mysql::DbInfo>,
    pub events: VecDeque<UiEvent>,
    pub lan_ips: Vec<String>,
    pub lan_ports: HashMap<String, u16>,
    pub busy: bool,
    pub log: VecDeque<String>,
    pub generation: u64,
}

pub type SharedRef = Arc<Mutex<Shared>>;

pub fn log(shared: &SharedRef, msg: impl Into<String>) {
    let msg = msg.into();
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    let stamp = format!("{:02}:{:02}:{:02}", now.hour(), now.minute(), now.second());
    let line_prefix = format!("[{stamp}] ");
    {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(paths::logs_dir().join("nivora.log"))
        {
            let _ = writeln!(f, "{line_prefix}{msg}");
        }
    }
    let mut s = shared.lock().unwrap();
    for (i, l) in msg.lines().enumerate() {
        s.log.push_back(if i == 0 {
            format!("{line_prefix}{l}")
        } else {
            format!("           {l}")
        });
    }
    while s.log.len() > 1500 {
        s.log.pop_front();
    }
}

struct Proc {
    child: Child,
    job: Job,
}

struct Pool {
    plan: PoolPlan,
    stack: Stack,
    ini: PathBuf,
    workers: Vec<Option<Child>>,
    job: Job,
}

struct PyApp {
    proc: Proc,
    port: u16,
}

struct TunnelApp {
    proc: Proc,
    log_file: PathBuf,
    url_announced: bool,
}

struct Worker {
    shared: SharedRef,
    ctx: eframe::egui::Context,
    settings: Settings,
    inv: Inventory,
    apache: Option<Proc>,
    mysql: Option<(Proc, Stack)>,
    mdns: Option<mdns::MdnsResponder>,
    dns: Option<dns::DnsServer>,
    pools: Vec<Pool>,
    py_apps: HashMap<String, PyApp>,
    tunnels: HashMap<String, TunnelApp>,
    last_tick: Instant,
}

pub fn spawn(
    shared: SharedRef,
    ctx: eframe::egui::Context,
    settings: Settings,
    inv: Inventory,
) -> Sender<Cmd> {
    let (tx, rx) = std::sync::mpsc::channel();
    let w = Worker {
        shared,
        ctx,
        settings,
        inv,
        apache: None,
        mysql: None,
        mdns: None,
        dns: None,
        pools: Vec::new(),
        py_apps: HashMap::new(),
        tunnels: HashMap::new(),
        last_tick: Instant::now(),
    };
    std::thread::Builder::new()
        .name("nivora-supervisor".into())
        .spawn(move || w.run(rx))
        .expect("spawn supervisor");
    tx
}

impl Worker {
    fn run(mut self, rx: Receiver<Cmd>) {
        self.refresh_lan_ips();
        loop {
            match rx.recv_timeout(Duration::from_millis(1000)) {
                Ok(Cmd::Shutdown(done)) => {
                    self.stop_all();
                    let _ = done.send(());
                    return;
                }
                Ok(cmd) => {
                    self.set_busy(true);
                    self.handle(cmd);
                    self.set_busy(false);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.stop_all();
                    return;
                }
            }
            if self.last_tick.elapsed() >= Duration::from_millis(900) {
                self.tick();
                self.last_tick = Instant::now();
            }
        }
    }

    fn refresh_lan_ips(&self) {
        let ips = netinfo::all_lan_ips();
        self.shared.lock().unwrap().lan_ips = ips;
        self.ctx.request_repaint();
    }

    fn log(&self, msg: impl Into<String>) {
        log(&self.shared, msg);
        self.ctx.request_repaint();
    }

    fn event(&self, ev: UiEvent) {
        self.shared.lock().unwrap().events.push_back(ev);
        self.ctx.request_repaint();
    }

    fn notice(&self, msg: impl Into<String>, error: bool) {
        self.event(UiEvent::Notice {
            msg: msg.into(),
            error,
        });
    }

    fn mysql_stack(&self) -> Option<Stack> {
        self.mysql.as_ref().map(|(_, s)| s.clone())
    }

    fn refresh_databases(&self) {
        let list = match &self.mysql {
            Some((_, stack)) => match mysql::list_databases(
                stack,
                self.settings.mysql_port,
                &self.settings.mysql_root_password,
            ) {
                Ok(l) => l,
                Err(e) => {
                    self.log(format!("WARNING: could not list databases: {e:#}"));
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        self.shared.lock().unwrap().databases = list;
        self.ctx.request_repaint();
    }

    fn set_busy(&self, b: bool) {
        let mut s = self.shared.lock().unwrap();
        s.busy = b;
        if !b {
            s.generation += 1;
        }
        drop(s);
        self.ctx.request_repaint();
    }

    fn set_apache(&self, st: State) {
        self.shared.lock().unwrap().apache = st;
        self.ctx.request_repaint();
    }
    fn set_mysql(&self, st: State) {
        self.shared.lock().unwrap().mysql = st;
        self.ctx.request_repaint();
    }
    fn set_python_state(&self, host_name: &str, port: u16, st: State) {
        self.shared
            .lock()
            .unwrap()
            .python_apps
            .insert(host_name.to_string(), PythonInfo { state: st, port });
        self.ctx.request_repaint();
    }

    fn publish_pools(&self) {
        let info: Vec<PoolInfo> = self
            .pools
            .iter()
            .map(|p| PoolInfo {
                version: p.plan.version.clone(),
                ports: p.plan.ports.clone(),
                alive: p.workers.iter().filter(|w| w.is_some()).count(),
            })
            .collect();
        self.shared.lock().unwrap().pools = info;
        self.ctx.request_repaint();
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Update(s, i) => {
                self.settings = *s;
                self.inv = *i;
                // Stop any Python app whose host was deleted or disabled
                let active_names: Vec<String> = self
                    .settings
                    .enabled_hosts()
                    .filter(|h| h.is_python())
                    .map(|h| h.name.clone())
                    .collect();
                let running_names: Vec<String> = self.py_apps.keys().cloned().collect();
                for name in running_names {
                    if !active_names.contains(&name) {
                        self.stop_python(&name);
                    }
                }
                if self.apache.is_some() {
                    let (lan_ips, lan_ports) = {
                        let s = self.shared.lock().unwrap();
                        (s.lan_ips.clone(), s.lan_ports.clone())
                    };
                    self.sync_mdns(&lan_ips);
                    self.sync_dns(&lan_ips);
                    let _ = lan_portal::generate_portal(
                        &self.settings,
                        &lan_ports,
                        &lan_ips,
                        phpmyadmin::find_dir().is_some(),
                        self.dns.is_some(),
                    );
                } else {
                    if !self.settings.listen_lan {
                        self.stop_mdns();
                    }
                    if !self.settings.listen_lan || !self.settings.lan_dns_enabled {
                        self.stop_dns();
                    }
                }
            }
            Cmd::StartAll => {
                self.refresh_lan_ips();
                self.start_mysql_logged();
                self.start_autostart_python_apps();
                self.start_apache_logged();
            }
            Cmd::StopAll => self.stop_all(),
            Cmd::RestartAll => {
                self.stop_all();
                self.refresh_lan_ips();
                self.start_mysql_logged();
                self.start_autostart_python_apps();
                self.start_apache_logged();
            }
            Cmd::StartApache => {
                self.refresh_lan_ips();
                self.start_autostart_python_apps();
                self.start_apache_logged();
            }
            Cmd::StopApache => self.stop_apache(),
            Cmd::RestartApache => {
                self.stop_apache();
                self.refresh_lan_ips();
                self.start_autostart_python_apps();
                self.start_apache_logged();
            }
            Cmd::StartMysql => self.start_mysql_logged(),
            Cmd::StopMysql => self.stop_mysql(),
            Cmd::RestartMysql => {
                self.stop_mysql();
                self.start_mysql_logged();
            }
            Cmd::StartPython(name) => self.start_python_logged(&name),
            Cmd::StopPython(name) => self.stop_python(&name),
            Cmd::RestartPython(name) => {
                self.stop_python(&name);
                self.start_python_logged(&name);
            }
            Cmd::SetupPythonEnv {
                host_name,
                extra_packages,
            } => self.setup_python_env(&host_name, &extra_packages),
            Cmd::ChangeMysqlPassword { old, new } => match &self.mysql {
                Some((_, stack)) => {
                    match mysql::change_root_password(stack, self.settings.mysql_port, &old, &new) {
                        Ok(_) => {
                            self.settings.mysql_root_password = new.clone();
                            if let Some(pma) = phpmyadmin::find_dir() {
                                let _ = phpmyadmin::configure(&pma, &self.settings);
                            }
                            self.log("MySQL root password changed.");
                            self.event(UiEvent::MysqlPasswordChanged(new));
                        }
                        Err(e) => {
                            let msg = format!("ERROR changing MySQL password: {e:#}");
                            self.log(&msg);
                            self.notice(msg, true);
                        }
                    }
                }
                None => self.notice("Start MySQL first to change the root password.", true),
            },
            Cmd::ListDatabases => self.refresh_databases(),
            Cmd::CreateDatabase { name, user } => {
                let Some(stack) = self.mysql_stack() else {
                    self.notice("Start MySQL first to create a database. / กรุณาเริ่ม MySQL ก่อน", true);
                    return;
                };
                let user_ref = user.as_ref().map(|(u, p)| (u.as_str(), p.as_str()));
                match mysql::create_database(
                    &stack,
                    self.settings.mysql_port,
                    &self.settings.mysql_root_password,
                    &name,
                    user_ref,
                ) {
                    Ok(()) => {
                        let msg = match &user {
                            Some((u, _)) => format!(
                                "สร้างฐานข้อมูล '{name}' (utf8mb4) และผู้ใช้ '{u}' เรียบร้อย / Database '{name}' and user '{u}' created."
                            ),
                            None => format!(
                                "สร้างฐานข้อมูล '{name}' (utf8mb4) เรียบร้อย / Database '{name}' created."
                            ),
                        };
                        self.log(&msg);
                        self.notice(msg, false);
                    }
                    Err(e) => {
                        let msg = format!("ERROR creating database '{name}': {e:#}");
                        self.log(&msg);
                        self.notice(msg, true);
                    }
                }
                self.refresh_databases();
            }
            Cmd::DropDatabase { name } => {
                let Some(stack) = self.mysql_stack() else {
                    self.notice("Start MySQL first. / กรุณาเริ่ม MySQL ก่อน", true);
                    return;
                };
                match mysql::drop_database(
                    &stack,
                    self.settings.mysql_port,
                    &self.settings.mysql_root_password,
                    &name,
                ) {
                    Ok(()) => {
                        let msg = format!("ลบฐานข้อมูล '{name}' แล้ว / Database '{name}' dropped.");
                        self.log(&msg);
                        self.notice(msg, false);
                    }
                    Err(e) => {
                        let msg = format!("ERROR dropping database '{name}': {e:#}");
                        self.log(&msg);
                        self.notice(msg, true);
                    }
                }
                self.refresh_databases();
            }
            Cmd::ExportDatabase { name, dest } => {
                let Some(stack) = self.mysql_stack() else {
                    self.notice("Start MySQL first. / กรุณาเริ่ม MySQL ก่อน", true);
                    return;
                };
                self.log(format!("Exporting database '{name}' -> {} ...", dest.display()));
                match mysql::export_database(
                    &stack,
                    self.settings.mysql_port,
                    &self.settings.mysql_root_password,
                    &name,
                    &dest,
                ) {
                    Ok(()) => {
                        let msg = format!(
                            "สำรองฐานข้อมูล '{name}' เป็นไฟล์ {} สำเร็จ / Export complete.",
                            dest.display()
                        );
                        self.log(&msg);
                        self.notice(msg, false);
                    }
                    Err(e) => {
                        let msg = format!("ERROR exporting '{name}': {e:#}");
                        self.log(&msg);
                        self.notice(msg, true);
                    }
                }
            }
            Cmd::ImportSql { name, src } => {
                let Some(stack) = self.mysql_stack() else {
                    self.notice("Start MySQL first. / กรุณาเริ่ม MySQL ก่อน", true);
                    return;
                };
                self.log(format!("Importing {} -> database '{name}' ...", src.display()));
                match mysql::import_sql(
                    &stack,
                    self.settings.mysql_port,
                    &self.settings.mysql_root_password,
                    &name,
                    &src,
                ) {
                    Ok(()) => {
                        let msg = format!(
                            "นำเข้าไฟล์ SQL เข้าฐานข้อมูล '{name}' สำเร็จ / Import complete."
                        );
                        self.log(&msg);
                        self.notice(msg, false);
                    }
                    Err(e) => {
                        let msg = format!("ERROR importing into '{name}': {e:#}");
                        self.log(&msg);
                        self.notice(msg, true);
                    }
                }
                self.refresh_databases();
            }
            Cmd::SyncHosts => self.sync_hosts(),
            Cmd::StartTunnel(name) => self.start_tunnel_logged(&name),
            Cmd::StopTunnel(name) => self.stop_tunnel(&name),
            Cmd::Shutdown(_) => {}
        }
    }

    fn stop_all(&mut self) {
        self.stop_all_tunnels();
        self.stop_apache();
        self.stop_all_python();
        self.stop_mysql();
    }

    // ------------------------------------------------------------------ health

    fn tick(&mut self) {
        let mut apache_died = false;
        if let Some(p) = &mut self.apache {
            if let Ok(Some(status)) = p.child.try_wait() {
                apache_died = true;
                let tail = tail_file(&apache::error_log(), 1500);
                self.shared.lock().unwrap().apache = State::Error(format!(
                    "Apache stopped unexpectedly ({status}).\n{}",
                    tail.trim()
                ));
            }
        }
        if apache_died {
            self.apache = None;
            self.stop_pools();
            self.log("Apache stopped unexpectedly - see the Apache error log.");
        }

        let mut mysql_died = false;
        if let Some((p, stack)) = &mut self.mysql {
            if let Ok(Some(status)) = p.child.try_wait() {
                mysql_died = true;
                let tail = tail_file(&mysql::error_log(stack), 1500);
                self.shared.lock().unwrap().mysql =
                    State::Error(format!("MySQL stopped unexpectedly ({status}).\n{}", tail.trim()));
            }
        }
        if mysql_died {
            self.mysql = None;
            let mut s = self.shared.lock().unwrap();
            s.mysql_version = None;
            s.databases.clear();
            drop(s);
            self.log("MySQL stopped unexpectedly - see the MySQL error log.");
        }

        // Check managed Python apps
        let mut py_died: Vec<(String, u16, String)> = Vec::new();
        for (name, app) in &mut self.py_apps {
            if let Ok(Some(status)) = app.proc.child.try_wait() {
                let tail = tail_file(&python::log_path(name), 1500);
                py_died.push((
                    name.clone(),
                    app.port,
                    format!("Python app '{name}' exited ({status}).\n{}", tail.trim()),
                ));
            }
        }
        for (name, port, err) in py_died {
            self.py_apps.remove(&name);
            self.set_python_state(&name, port, State::Error(err));
            self.log(format!(
                "ERROR: Python app '{name}' stopped - check Python ({name}) log."
            ));
        }

        // Check Cloudflare HTTPS tunnels (and capture assigned trycloudflare.com URLs)
        let mut tun_died: Vec<(String, String)> = Vec::new();
        let mut tun_urls: Vec<(String, String)> = Vec::new();
        for (name, t) in &mut self.tunnels {
            if let Ok(Some(status)) = t.proc.child.try_wait() {
                let tail = tail_file(&t.log_file, 1200);
                tun_died.push((
                    name.clone(),
                    format!("Tunnel for '{name}' exited ({status}).\n{}", tail.trim()),
                ));
            } else if !t.url_announced {
                if let Some(url) = tunnel::extract_url(&t.log_file) {
                    t.url_announced = true;
                    tun_urls.push((name.clone(), url));
                }
            }
        }
        for (name, url) in tun_urls {
            self.shared.lock().unwrap().tunnels.insert(
                name.clone(),
                TunnelInfo {
                    state: State::Running,
                    url: url.clone(),
                },
            );
            self.log(format!("Zero-Install HTTPS Tunnel ready for '{name}': {url}"));
            self.ctx.request_repaint();
        }
        for (name, err) in tun_died {
            self.tunnels.remove(&name);
            self.shared.lock().unwrap().tunnels.insert(
                name.clone(),
                TunnelInfo {
                    state: State::Error(err),
                    url: String::new(),
                },
            );
            self.log(format!("Tunnel for '{name}' stopped."));
            self.ctx.request_repaint();
        }

        // Keep PHP workers alive
        if self.apache.is_some() {
            let mut changed = false;
            let mut restarted = Vec::new();
            for pool in &mut self.pools {
                for (i, slot) in pool.workers.iter_mut().enumerate() {
                    let dead = match slot {
                        Some(c) => matches!(c.try_wait(), Ok(Some(_))),
                        None => true,
                    };
                    if dead {
                        changed = true;
                        let port = pool.plan.ports[i];
                        *slot = match php::spawn_worker(&pool.stack, &pool.ini, port) {
                            Ok(c) => {
                                pool.job.assign(&c);
                                restarted.push(format!("{}:{}", pool.plan.version, port));
                                Some(c)
                            }
                            Err(_) => None,
                        };
                    }
                }
            }
            if changed {
                self.publish_pools();
                if !restarted.is_empty() {
                    self.log(format!("Restarted PHP worker(s): {}", restarted.join(", ")));
                }
            }
        }
    }

    // ------------------------------------------------------------------ hosts

    fn sync_hosts(&self) {
        if !self.settings.manage_hosts_file {
            return;
        }
        match hostsfile::sync(&self.settings) {
            Ok(hostsfile::SyncResult::Unchanged) => {}
            Ok(_) => self.log("Windows hosts file updated."),
            Err(e) => self.log(format!("WARNING: {e:#}")),
        }
    }

    // ------------------------------------------------------------------ Python

    fn start_autostart_python_apps(&mut self) {
        let names: Vec<String> = self
            .settings
            .enabled_hosts()
            .filter(|h| h.is_python() && h.python.auto_start)
            .map(|h| h.name.clone())
            .collect();
        for name in names {
            if !self.py_apps.contains_key(&name) {
                self.start_python_logged(&name);
            }
        }
    }

    fn start_python_logged(&mut self, host_name: &str) {
        if self.py_apps.contains_key(host_name) {
            return;
        }
        let Some(host) = self.settings.hosts.iter().find(|h| h.name == host_name).cloned() else {
            self.log(format!("ERROR: Host '{host_name}' not found."));
            return;
        };
        let port = self.settings.effective_python_port(&host.name);
        self.set_python_state(&host.name, port, State::Starting);
        match self.start_python_one(&host, port) {
            Ok(()) => {
                self.set_python_state(&host.name, port, State::Running);
                self.log(format!(
                    "Python app '{}' is running on internal port {} (proxied via {})",
                    host.name,
                    port,
                    host.url(host.ssl, self.settings.http_port, self.settings.https_port)
                ));
            }
            Err(e) => {
                let msg = format!("{e:#}");
                self.log(format!("ERROR starting Python app '{}': {msg}", host.name));
                self.set_python_state(&host.name, port, State::Error(msg));
            }
        }
    }

    fn start_python_one(&mut self, host: &Host, port: u16) -> anyhow::Result<()> {
        sites::create_python_site_folder(&host.docroot, &host.name)?;
        if !port_free(port) {
            anyhow::bail!(
                "Internal port {port} for Python app '{}' is already in use. Change its port in Host settings.",
                host.name
            );
        }
        let py_exe = python::resolve_interpreter(host, &self.inv, &self.settings.default_python)?;
        self.log(format!(
            "Starting Python app '{}' ({}) on 127.0.0.1:{port} ...",
            host.name,
            py_exe.display()
        ));
        let child = python::spawn_app(host, &py_exe, port)?;
        let job = Job::new()?;
        job.assign(&child);
        let mut proc = Proc { child, job };

        let deadline = Instant::now() + Duration::from_secs(45);
        while !port_bound_loopback(port) {
            if let Ok(Some(st)) = proc.child.try_wait() {
                let tail = tail_file(&python::log_path(&host.name), 2000);
                anyhow::bail!("Python process exited ({st}):\n{}", tail.trim());
            }
            if Instant::now() > deadline {
                proc.job.terminate();
                let tail = tail_file(&python::log_path(&host.name), 2000);
                anyhow::bail!(
                    "Python app '{}' did not bind to 127.0.0.1:{port} within 45s (make sure your app listens on PORT={port}).\n{}",
                    host.name,
                    tail.trim()
                );
            }
            std::thread::sleep(Duration::from_millis(150));
        }

        self.py_apps.insert(host.name.clone(), PyApp { proc, port });
        Ok(())
    }

    fn stop_python(&mut self, host_name: &str) {
        if let Some(mut app) = self.py_apps.remove(host_name) {
            self.set_python_state(host_name, app.port, State::Stopping);
            app.proc.job.terminate();
            let _ = app.proc.child.kill();
            let _ = app.proc.child.wait();
            self.set_python_state(host_name, app.port, State::Stopped);
            self.log(format!("Python app '{host_name}' stopped."));
        }
    }

    fn stop_all_python(&mut self) {
        let names: Vec<String> = self.py_apps.keys().cloned().collect();
        for n in names {
            self.stop_python(&n);
        }
    }

    fn setup_python_env(&mut self, host_name: &str, extra_packages: &str) {
        let Some(host) = self.settings.hosts.iter().find(|h| h.name == host_name).cloned() else {
            return;
        };
        let Some(base_stack) = self.inv.pick(Kind::Python, &self.settings.default_python) else {
            self.log("ERROR: No base Python installation found on this computer.");
            return;
        };
        let base_py = base_stack.python_exe();
        self.log(format!(
            "Setting up .venv & packages for '{}' using {} ...",
            host.name,
            base_py.display()
        ));
        match python::setup_venv_and_install(&host.docroot, &base_py, extra_packages, &host.name) {
            Ok(msg) => self.log(format!("Python env for '{}': {msg}", host.name)),
            Err(e) => self.log(format!("ERROR setting up Python env for '{}': {e:#}", host.name)),
        }
    }

    // ------------------------------------------------------------------ PHP

    fn plan_pools(&self) -> anyhow::Result<(Vec<(PoolPlan, Stack)>, HashMap<String, String>)> {
        let default = self.inv.pick(Kind::Php, &self.settings.default_php).cloned();

        let mut wanted: Vec<Stack> = Vec::new();
        let mut host_map = HashMap::new();
        for h in self.settings.enabled_hosts() {
            // Pure root-mounted Python hosts don't require PHP unless sub-path mounted
            let needs_php = !h.is_python() || python::normalize_mount_path(&h.python.mount_path) != "/";
            if !needs_php {
                continue;
            }
            let Some(def) = &default else {
                anyhow::bail!("No PHP version found. Put a PHP build into stacks/php/ and press Rescan.");
            };
            let st = if h.php.is_empty() {
                def.clone()
            } else {
                self.inv.find(Kind::Php, &h.php).cloned().unwrap_or_else(|| {
                    log(
                        &self.shared,
                        format!("PHP {} for {} not found, using {}", h.php, h.name, def.version),
                    );
                    def.clone()
                })
            };
            host_map.insert(h.name.clone(), php::pool_name(&st.version));
            if !wanted.iter().any(|w| w.version == st.version) {
                wanted.push(st);
            }
        }
        if phpmyadmin::find_dir().is_some() {
            if let Some(def) = &default {
                if !wanted.iter().any(|w| w.version == def.version) {
                    wanted.push(def.clone());
                }
            }
        }
        let n = self.settings.php_workers.clamp(1, 32) as u16;
        let plans = wanted
            .into_iter()
            .map(|st| {
                let idx = self.inv.index_of(Kind::Php, &st.version).unwrap_or(0) as u16;
                let base = self.settings.php_base_port + idx * 40;
                let plan = PoolPlan {
                    version: st.version.clone(),
                    name: php::pool_name(&st.version),
                    ports: (0..n).map(|k| base + k).collect(),
                };
                (plan, st)
            })
            .collect();
        Ok((plans, host_map))
    }

    fn start_pools(&mut self, plans: Vec<(PoolPlan, Stack)>) -> anyhow::Result<()> {
        self.stop_pools();
        for (plan, stack) in plans {
            if !stack.php_cgi().exists() {
                anyhow::bail!("php-cgi.exe not found in {}", stack.path.display());
            }
            for port in &plan.ports {
                if !port_free(*port) {
                    anyhow::bail!(
                        "Port {port} (PHP {}) is already in use. Change 'PHP base port' in Settings.",
                        plan.version
                    );
                }
            }
            let ini = php::ensure_ini(&stack, &self.settings)?;
            let job = Job::new()?;
            let mut workers = Vec::new();
            for port in &plan.ports {
                let c = php::spawn_worker(&stack, &ini, *port)
                    .with_context(|| format!("starting php-cgi for PHP {}", plan.version))?;
                job.assign(&c);
                workers.push(Some(c));
            }
            self.log(format!(
                "PHP {} starting ({} workers, ports {}-{}) ...",
                plan.version,
                plan.ports.len(),
                plan.ports.first().unwrap(),
                plan.ports.last().unwrap()
            ));
            self.pools.push(Pool {
                plan,
                stack,
                ini,
                workers,
                job,
            });
        }

        // Wait up to 45s (antivirus / EDR DLL scanning on cold start can take 10-20s)
        // using `port_bound_loopback` so we never send dummy empty TCP connections to php-cgi.
        let deadline = Instant::now() + Duration::from_secs(45);
        for pool in &mut self.pools {
            for (i, port) in pool.plan.ports.iter().enumerate() {
                while !port_bound_loopback(*port) {
                    if let Some(c) = &mut pool.workers[i] {
                        if let Ok(Some(st)) = c.try_wait() {
                            let (_, out) = run_capture(
                                hidden(pool.stack.php_cli())
                                    .arg("-c")
                                    .arg(&pool.ini)
                                    .arg("-v")
                                    .current_dir(&pool.stack.path),
                            )
                            .unwrap_or_default();
                            anyhow::bail!(
                                "php-cgi (PHP {}) exited immediately ({st}). Is the Visual C++ Redistributable installed?\n{}",
                                pool.plan.version,
                                out.trim()
                            );
                        }
                    }
                    if Instant::now() > deadline {
                        anyhow::bail!(
                            "PHP {} worker on port {port} did not bind within 45s",
                            pool.plan.version
                        );
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
            }
            log(
                &self.shared,
                format!("PHP {} FastCGI pool ready.", pool.plan.version),
            );
            self.ctx.request_repaint();
        }
        self.publish_pools();
        Ok(())
    }

    fn stop_pools(&mut self) {
        for p in self.pools.drain(..) {
            p.job.terminate();
            for mut c in p.workers.into_iter().flatten() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
        self.publish_pools();
    }

    // ------------------------------------------------------------------ Apache

    fn start_apache_logged(&mut self) {
        if self.apache.is_some() {
            return;
        }
        self.set_apache(State::Starting);
        match self.start_apache() {
            Ok(v) => {
                let mut s = self.shared.lock().unwrap();
                s.apache = State::Running;
                s.apache_version = Some(v.clone());
                drop(s);
                self.log(format!(
                    "Apache {v} is running on port {}{}",
                    self.settings.http_port,
                    if self.settings.any_ssl() {
                        format!(" and {} (HTTPS)", self.settings.https_port)
                    } else {
                        String::new()
                    }
                ));
            }
            Err(e) => {
                self.stop_pools();
                let msg = format!("{e:#}");
                self.log(format!("ERROR starting Apache: {msg}"));
                self.set_apache(State::Error(msg));
            }
        }
    }

    fn start_apache(&mut self) -> anyhow::Result<String> {
        let apache = self
            .inv
            .pick(Kind::Apache, &self.settings.apache_version)
            .cloned()
            .context("No Apache found. Put an Apache build into stacks/apache/ and press Rescan.")?;
        apache::check_modules(&apache)?;
        self.log(format!("Starting Apache {} ...", apache.version));

        let use_ssl = self.settings.any_ssl() && apache.has_module("mod_ssl.so");
        if !port_free(self.settings.http_port) {
            anyhow::bail!(
                "Port {} is already in use (IIS, Skype, another Apache/XAMPP?). Stop that program or change the HTTP port in Settings.",
                self.settings.http_port
            );
        }
        if use_ssl && !port_free(self.settings.https_port) {
            anyhow::bail!(
                "Port {} is already in use. Stop that program or change the HTTPS port in Settings.",
                self.settings.https_port
            );
        }

        for h in self.settings.enabled_hosts() {
            if h.is_python() {
                sites::create_python_site_folder(&h.docroot, &h.name)?;
            } else if !h.docroot.exists() {
                sites::create_site_folder(&h.docroot, &h.name)?;
            }
        }

        let lan_ips = netinfo::all_lan_ips();
        self.shared.lock().unwrap().lan_ips = lan_ips.clone();

        // Resolve conflict-free dedicated LAN ports (`https://192.168.1.50:8441/`, `:8442/`, ...)
        let mut lan_ports = HashMap::new();
        if self.settings.listen_lan {
            let wanted = self.settings.configured_lan_ports();
            let mut used = vec![
                self.settings.http_port,
                self.settings.https_port,
                self.settings.mysql_port,
                47_831,
            ];
            for h in self.settings.enabled_hosts() {
                if h.is_python() {
                    let py_p = self.settings.effective_python_port(&h.name);
                    if !used.contains(&py_p) {
                        used.push(py_p);
                    }
                }
            }
            let mut ordered: Vec<&Host> = self.settings.enabled_hosts().collect();
            ordered.sort_by_key(|h| if h.name == "localhost" { 1 } else { 0 });
            for h in ordered {
                if let Some(&cand0) = wanted.get(&h.name) {
                    let mut cand = cand0;
                    while used.contains(&cand) || !port_free(cand) {
                        cand = cand.saturating_add(1);
                        if cand > 65000 {
                            break;
                        }
                    }
                    if cand <= 65000 && port_free(cand) {
                        used.push(cand);
                        lan_ports.insert(h.name.clone(), cand);
                    }
                }
            }
        }

        // Issue certificates (use real/Let's Encrypt custom SSL cert when present, otherwise
        // Nivora's local Root CA with companion `www.`/bare domain, LAN sslip.io aliases, and LAN IPs)
        let mut certs_map = HashMap::new();
        if use_ssl {
            if self.settings.needs_local_ca() {
                if certs::ensure_ca()? {
                    self.log("Created local HTTPS Root CA. Click 'Trust HTTPS Certificate' so browsers show Secure.");
                }
                let _ = run_capture(
                    hidden("certutil")
                        .args(["-addstore", "Root"])
                        .arg(certs::ca_cert_path()),
                );
            }

            for h in self.settings.enabled_hosts().filter(|h| h.ssl) {
                if h.has_custom_ssl() {
                    certs_map.insert(
                        h.name.clone(),
                        (h.custom_ssl_cert.clone(), h.custom_ssl_key.clone()),
                    );
                    continue;
                }
                let mut cert_names = self.settings.effective_host_names(h);
                for alias in netinfo::lan_wildcard_aliases(&h.name, &lan_ips) {
                    if !cert_names.iter().any(|x| x.eq_ignore_ascii_case(&alias)) {
                        cert_names.push(alias);
                    }
                }
                for ip in &lan_ips {
                    if !cert_names.contains(ip) {
                        cert_names.push(ip.clone());
                    }
                }
                let pair = certs::ensure_host_cert(&cert_names)
                    .with_context(|| format!("creating certificate for {}", h.name))?;
                certs_map.insert(h.name.clone(), pair);
            }

            // Dedicated certificate for the Nivora LAN Portal (`https://<LAN-IP>/`)
            if self.settings.needs_local_ca() {
                let mut portal_names = vec!["nivora.lan".to_string()];
                for ip in &lan_ips {
                    if !portal_names.contains(ip) {
                        portal_names.push(ip.clone());
                    }
                }
                if let Ok(pair) = certs::ensure_host_cert(&portal_names) {
                    certs_map.insert(LAN_PORTAL_HOST.to_string(), pair);
                }
            }
        }

        self.sync_hosts();
        self.sync_mdns(&lan_ips);
        self.sync_dns(&lan_ips);
        if lan_portal::try_apply_firewall_if_admin(&self.settings, &lan_ports) {
            self.log("Windows Firewall rules (Web TCP + mDNS .local UDP 5353 + LAN DNS) updated.");
        }
        let _ = lan_portal::write_server_admin_script(&self.settings, &lan_ports);

        let (plans, host_map) = self.plan_pools()?;
        let pool_plans: Vec<PoolPlan> = plans.iter().map(|(p, _)| p.clone()).collect();
        self.start_pools(plans)?;

        let mut python_ports = HashMap::new();
        for h in self.settings.enabled_hosts().filter(|h| h.is_python()) {
            python_ports.insert(h.name.clone(), self.settings.effective_python_port(&h.name));
        }

        let default_php_ver = self
            .inv
            .pick(Kind::Php, &self.settings.default_php)
            .map(|s| php::pool_name(&s.version))
            .unwrap_or_default();
        let pma_dir = phpmyadmin::find_dir();
        if let Some(dir) = &pma_dir {
            if let Err(e) = phpmyadmin::configure(dir, &self.settings) {
                self.log(format!("WARNING: could not write phpMyAdmin config: {e:#}"));
            }
        }
        let _ = lan_portal::generate_portal(
            &self.settings,
            &lan_ports,
            &lan_ips,
            pma_dir.is_some(),
            self.dns.is_some(),
        );
        let pma_arg = pma_dir.as_deref().map(|d| (d, default_php_ver.as_str()));

        let conf = apache::generate(
            &self.settings,
            &apache,
            &pool_plans,
            &host_map,
            &python_ports,
            &certs_map,
            pma_arg,
            &lan_ips,
            &lan_ports,
        );
        let conf_path = apache::conf_path(&apache);
        std::fs::create_dir_all(conf_path.parent().unwrap())?;
        std::fs::write(&conf_path, conf)?;
        let custom = apache::custom_conf_path();
        if !custom.exists() {
            let _ = std::fs::write(
                &custom,
                "# Your own Apache directives. Included at the end of the generated httpd.conf.\r\n",
            );
        }

        let (ok, out) = run_capture(
            hidden(apache.httpd())
                .arg("-t")
                .arg("-f")
                .arg(&conf_path)
                .current_dir(&apache.path),
        )?;
        if !ok {
            anyhow::bail!("Apache configuration test failed:\n{}", out.trim());
        }

        let _ = std::fs::remove_file(paths::run_dir().join("httpd.pid"));
        let out = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(paths::logs_dir().join("apache_console.log"))?;
        let err = out.try_clone()?;
        let child = hidden(apache.httpd())
            .arg("-f")
            .arg(&conf_path)
            .current_dir(&apache.path)
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .spawn()
            .context("starting httpd.exe")?;
        let job = Job::new()?;
        job.assign(&child);
        let mut proc = Proc { child, job };

        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Ok(Some(st)) = proc.child.try_wait() {
                let console = tail_file(&paths::logs_dir().join("apache_console.log"), 1500);
                let errlog = tail_file(&apache::error_log(), 1500);
                anyhow::bail!("httpd.exe exited ({st}).\n{}\n{}", console.trim(), errlog.trim());
            }
            if port_open(self.settings.http_port) {
                break;
            }
            if Instant::now() > deadline {
                proc.job.terminate();
                anyhow::bail!("Apache did not open port {} within 30s", self.settings.http_port);
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        self.shared.lock().unwrap().lan_ports = lan_ports;
        self.apache = Some(proc);
        Ok(apache.version)
    }

    fn stop_apache(&mut self) {
        if let Some(mut p) = self.apache.take() {
            self.set_apache(State::Stopping);
            p.job.terminate();
            let _ = p.child.kill();
            let _ = p.child.wait();
            self.log("Apache stopped.");
        }
        self.stop_mdns();
        self.stop_dns();
        self.stop_pools();
        let mut s = self.shared.lock().unwrap();
        if s.apache.is_active() {
            s.apache = State::Stopped;
        }
        s.apache_version = None;
        s.lan_ports.clear();
        drop(s);
        self.ctx.request_repaint();
    }

    fn sync_mdns(&mut self, lan_ips: &[String]) {
        if !self.settings.listen_lan {
            self.stop_mdns();
            return;
        }
        if let Some(existing) = &self.mdns {
            existing.update(&self.settings, lan_ips);
            return;
        }
        match mdns::MdnsResponder::start(&self.settings, lan_ips) {
            Ok(srv) => {
                self.log(format!(
                    "Nivora mDNS (.local) Responder active on UDP 224.0.0.251:5353 -> {}",
                    lan_ips.first().map(String::as_str).unwrap_or("127.0.0.1")
                ));
                self.shared.lock().unwrap().mdns = State::Running;
                self.mdns = Some(srv);
                self.ctx.request_repaint();
            }
            Err(e) => {
                let msg = format!("{e:#}");
                self.log(format!("NOTE (mDNS .local): {msg}"));
                self.shared.lock().unwrap().mdns = State::Error(msg);
                self.ctx.request_repaint();
            }
        }
    }

    fn stop_mdns(&mut self) {
        if let Some(srv) = self.mdns.take() {
            srv.stop();
        }
        self.shared.lock().unwrap().mdns = State::Stopped;
        self.ctx.request_repaint();
    }

    fn sync_dns(&mut self, lan_ips: &[String]) {
        if !self.settings.listen_lan || !self.settings.lan_dns_enabled {
            self.stop_dns();
            return;
        }
        let want_port = self.settings.lan_dns_port.max(1);
        if let Some(existing) = &self.dns {
            if existing.port() == want_port {
                existing.update(&self.settings, lan_ips);
                return;
            }
        }
        self.stop_dns();
        match dns::DnsServer::start(want_port, &self.settings, lan_ips) {
            Ok(srv) => {
                self.log(format!(
                    "Nivora LAN DNS Server listening on 0.0.0.0:{want_port} (resolves custom domains -> {})",
                    lan_ips.first().map(String::as_str).unwrap_or("127.0.0.1")
                ));
                let mut s = self.shared.lock().unwrap();
                s.dns = State::Running;
                s.dns_port = want_port;
                drop(s);
                self.dns = Some(srv);
                self.ctx.request_repaint();
            }
            Err(e) => {
                let msg = format!("{e:#}");
                self.log(format!("NOTE (LAN DNS): {msg}"));
                let mut s = self.shared.lock().unwrap();
                s.dns = State::Error(msg);
                s.dns_port = want_port;
                drop(s);
                self.ctx.request_repaint();
            }
        }
    }

    fn stop_dns(&mut self) {
        if let Some(srv) = self.dns.take() {
            srv.stop();
        }
        let mut s = self.shared.lock().unwrap();
        s.dns = State::Stopped;
        s.dns_port = 0;
        drop(s);
        self.ctx.request_repaint();
    }

    // ------------------------------------------------------------------ Zero-Install HTTPS Tunnels

    fn start_tunnel_logged(&mut self, host_name: &str) {
        if self.tunnels.contains_key(host_name) {
            return;
        }
        if self.apache.is_none() {
            self.start_autostart_python_apps();
            self.start_apache_logged();
            if self.apache.is_none() {
                return;
            }
        }
        let Some(host) = self.settings.hosts.iter().find(|h| h.name == host_name).cloned() else {
            self.log(format!("ERROR: Host '{host_name}' not found."));
            return;
        };

        self.shared.lock().unwrap().tunnels.insert(
            host.name.clone(),
            TunnelInfo {
                state: State::Starting,
                url: String::new(),
            },
        );
        self.ctx.request_repaint();

        let cf_exe = match tunnel::find_exe() {
            Some(p) => p,
            None => {
                self.log("Downloading official Cloudflare Tunnel (cloudflared.exe) ...");
                match tunnel::download() {
                    Ok(p) => {
                        self.log(format!("Downloaded cloudflared to {}", p.display()));
                        p
                    }
                    Err(e) => {
                        let msg = format!("{e:#}");
                        self.log(format!("ERROR downloading cloudflared: {msg}"));
                        self.shared.lock().unwrap().tunnels.insert(
                            host.name,
                            TunnelInfo {
                                state: State::Error(msg),
                                url: String::new(),
                            },
                        );
                        self.ctx.request_repaint();
                        return;
                    }
                }
            }
        };

        match tunnel::spawn_for_host(&cf_exe, &host, self.settings.http_port) {
            Ok((child, log_file)) => {
                let job = match Job::new() {
                    Ok(j) => j,
                    Err(e) => {
                        self.log(format!("ERROR creating tunnel job: {e}"));
                        return;
                    }
                };
                job.assign(&child);
                let mut url_announced = false;
                let mut found_url = String::new();
                let deadline = Instant::now() + Duration::from_secs(14);
                while Instant::now() < deadline {
                    if let Some(u) = tunnel::extract_url(&log_file) {
                        url_announced = true;
                        found_url = u;
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }

                self.tunnels.insert(
                    host.name.clone(),
                    TunnelApp {
                        proc: Proc { child, job },
                        log_file,
                        url_announced,
                    },
                );
                let st = if url_announced {
                    self.log(format!(
                        "Zero-Install HTTPS link active for '{}': {}",
                        host.name, found_url
                    ));
                    State::Running
                } else {
                    self.log(format!(
                        "Starting Cloudflare Tunnel for '{}' (waiting for public URL...)",
                        host.name
                    ));
                    State::Starting
                };
                self.shared.lock().unwrap().tunnels.insert(
                    host.name,
                    TunnelInfo {
                        state: st,
                        url: found_url,
                    },
                );
                self.ctx.request_repaint();
            }
            Err(e) => {
                let msg = format!("{e:#}");
                self.log(format!("ERROR starting tunnel for '{}': {msg}", host.name));
                self.shared.lock().unwrap().tunnels.insert(
                    host.name,
                    TunnelInfo {
                        state: State::Error(msg),
                        url: String::new(),
                    },
                );
                self.ctx.request_repaint();
            }
        }
    }

    fn stop_tunnel(&mut self, host_name: &str) {
        if let Some(mut t) = self.tunnels.remove(host_name) {
            t.proc.job.terminate();
            let _ = t.proc.child.kill();
            let _ = t.proc.child.wait();
            self.log(format!("Tunnel for '{host_name}' stopped."));
        }
        self.shared.lock().unwrap().tunnels.remove(host_name);
        self.ctx.request_repaint();
    }

    fn stop_all_tunnels(&mut self) {
        let names: Vec<String> = self.tunnels.keys().cloned().collect();
        for n in names {
            self.stop_tunnel(&n);
        }
    }

    // ------------------------------------------------------------------ MySQL

    fn start_mysql_logged(&mut self) {
        if self.mysql.is_some() {
            return;
        }
        self.set_mysql(State::Starting);
        match self.start_mysql() {
            Ok(v) => {
                let mut s = self.shared.lock().unwrap();
                s.mysql = State::Running;
                s.mysql_version = Some(v.clone());
                drop(s);
                self.log(format!(
                    "MySQL {v} is running on port {}",
                    self.settings.mysql_port
                ));
                self.refresh_databases();
            }
            Err(e) => {
                let msg = format!("{e:#}");
                self.log(format!("ERROR starting MySQL: {msg}"));
                self.set_mysql(State::Error(msg));
            }
        }
    }

    fn start_mysql(&mut self) -> anyhow::Result<String> {
        let stack = self
            .inv
            .pick(Kind::Mysql, &self.settings.mysql_version)
            .cloned()
            .context("No MySQL found. Put a MySQL build into stacks/mysql/ and press Rescan.")?;
        self.log(format!("Starting MySQL {} ...", stack.version));
        if !port_free(self.settings.mysql_port) {
            anyhow::bail!(
                "Port {} is already in use (another MySQL running as a Windows service?). Stop it or change the MySQL port in Settings.",
                self.settings.mysql_port
            );
        }
        let ini = mysql::write_ini(&stack, &self.settings)?;
        if !mysql::is_initialized(&stack) {
            self.log(format!(
                "First start of MySQL {}: creating data folder (this can take a minute) ...",
                stack.version
            ));
            mysql::initialize(&stack, &ini)?;
        }
        let child = mysql::spawn_server(&stack, &ini).context("starting mysqld.exe")?;
        let job = Job::new()?;
        job.assign(&child);
        let mut proc = Proc { child, job };

        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            if let Ok(Some(st)) = proc.child.try_wait() {
                anyhow::bail!(
                    "mysqld.exe exited ({st}).\n{}",
                    tail_file(&mysql::error_log(&stack), 2500).trim()
                );
            }
            if port_open(self.settings.mysql_port) {
                break;
            }
            if Instant::now() > deadline {
                proc.job.terminate();
                anyhow::bail!("MySQL did not open port {} in time", self.settings.mysql_port);
            }
            std::thread::sleep(Duration::from_millis(250));
        }

        match mysql::ensure_root_password(
            &stack,
            self.settings.mysql_port,
            &self.settings.mysql_root_password,
        ) {
            Ok(true) => self.log("MySQL root password set (see Settings)."),
            Ok(false) => {}
            Err(e) => self.log(format!("WARNING: could not set MySQL root password: {e:#}")),
        }
        let v = stack.version.clone();
        self.mysql = Some((proc, stack));
        Ok(v)
    }

    fn stop_mysql(&mut self) {
        if let Some((mut p, stack)) = self.mysql.take() {
            self.set_mysql(State::Stopping);
            let graceful = mysql::shutdown(
                &stack,
                self.settings.mysql_port,
                &self.settings.mysql_root_password,
            );
            let deadline = Instant::now() + Duration::from_secs(if graceful { 30 } else { 0 });
            while Instant::now() < deadline {
                if let Ok(Some(_)) = p.child.try_wait() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            p.job.terminate();
            let _ = p.child.kill();
            let _ = p.child.wait();
            self.log(if graceful {
                "MySQL stopped."
            } else {
                "MySQL stopped (forced)."
            });
        }
        let mut s = self.shared.lock().unwrap();
        if s.mysql.is_active() {
            s.mysql = State::Stopped;
        }
        s.mysql_version = None;
        s.databases.clear();
        drop(s);
        self.ctx.request_repaint();
    }
}
