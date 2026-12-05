//! The service supervisor: a background thread that owns all server processes.
//! The UI sends [`Cmd`]s and reads the [`Shared`] status.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;

use crate::apache::{self, PoolPlan};
use crate::config::Settings;
use crate::process::{hidden, port_free, port_open, run_capture, tail_file, Job};
use crate::stacks::{Inventory, Kind, Stack};
use crate::{certs, hostsfile, mysql, paths, php, phpmyadmin};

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
    ChangeMysqlPassword {
        old: String,
        new: String,
    },
    CreateDatabase {
        name: String,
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

#[derive(Default)]
pub struct Shared {
    pub apache: State,
    pub mysql: State,
    pub apache_version: Option<String>,
    pub mysql_version: Option<String>,
    pub pools: Vec<PoolInfo>,
    pub busy: bool,
    pub log: VecDeque<String>,
    /// Bumped whenever an operation finishes (UI uses it to refresh things).
    pub generation: u64,
}

pub type SharedRef = Arc<Mutex<Shared>>;

pub fn log(shared: &SharedRef, msg: impl Into<String>) {
    let msg = msg.into();
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    let stamp = format!("{:02}:{:02}:{:02}", now.hour(), now.minute(), now.second());
    let line_prefix = format!("[{stamp}] ");
    // also persist to a log file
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

struct Worker {
    shared: SharedRef,
    ctx: eframe::egui::Context,
    settings: Settings,
    inv: Inventory,
    apache: Option<Proc>,
    mysql: Option<(Proc, Stack)>,
    pools: Vec<Pool>,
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
        pools: Vec::new(),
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

    fn log(&self, msg: impl Into<String>) {
        log(&self.shared, msg);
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
            }
            Cmd::StartAll => {
                self.start_apache_logged();
                self.start_mysql_logged();
            }
            Cmd::StopAll => self.stop_all(),
            Cmd::RestartAll => {
                self.stop_all();
                self.start_apache_logged();
                self.start_mysql_logged();
            }
            Cmd::StartApache => self.start_apache_logged(),
            Cmd::StopApache => self.stop_apache(),
            Cmd::RestartApache => {
                self.stop_apache();
                self.start_apache_logged();
            }
            Cmd::StartMysql => self.start_mysql_logged(),
            Cmd::StopMysql => self.stop_mysql(),
            Cmd::RestartMysql => {
                self.stop_mysql();
                self.start_mysql_logged();
            }
            Cmd::ChangeMysqlPassword { old, new } => match &self.mysql {
                Some((_, stack)) => {
                    match mysql::change_root_password(stack, self.settings.mysql_port, &old, &new) {
                        Ok(_) => {
                            self.settings.mysql_root_password = new;
                            if let Some(pma) = phpmyadmin::find_dir() {
                                let _ = phpmyadmin::configure(&pma, &self.settings);
                            }
                            self.log("MySQL root password changed.");
                        }
                        Err(e) => self.log(format!("ERROR changing MySQL password: {e:#}")),
                    }
                }
                None => self.log("Start MySQL first to change the root password."),
            },
            Cmd::CreateDatabase { name } => match &self.mysql {
                Some((_, stack)) => {
                    let safe: String = name
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                        .collect();
                    if safe.is_empty() {
                        self.log("ERROR: Invalid database name.");
                    } else {
                        let sql = format!(
                            "CREATE DATABASE IF NOT EXISTS `{safe}` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;"
                        );
                        match mysql::run_sql(
                            stack,
                            self.settings.mysql_port,
                            &self.settings.mysql_root_password,
                            &sql,
                        ) {
                            Ok(_) => self.log(format!("Database '{safe}' created (utf8mb4).")),
                            Err(e) => self.log(format!("ERROR creating database '{safe}': {e:#}")),
                        }
                    }
                }
                None => self.log("Start MySQL first to create a database."),
            },
            Cmd::SyncHosts => self.sync_hosts(),
            Cmd::Shutdown(_) => {}
        }
    }

    fn stop_all(&mut self) {
        self.stop_apache();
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
            self.shared.lock().unwrap().mysql_version = None;
            self.log("MySQL stopped unexpectedly - see the MySQL error log.");
        }

        // keep PHP workers alive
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

    // ------------------------------------------------------------------ PHP

    fn plan_pools(&self) -> anyhow::Result<(Vec<(PoolPlan, Stack)>, HashMap<String, String>)> {
        let default = self
            .inv
            .pick(Kind::Php, &self.settings.default_php)
            .cloned()
            .context("No PHP version found. Put a PHP build into stacks/php/ and press Rescan.")?;
        let mut wanted: Vec<Stack> = Vec::new();
        let mut host_map = HashMap::new();
        for h in self.settings.enabled_hosts() {
            let st = if h.php.is_empty() {
                default.clone()
            } else {
                self.inv.find(Kind::Php, &h.php).cloned().unwrap_or_else(|| {
                    log(
                        &self.shared,
                        format!(
                            "PHP {} for {} not found, using {}",
                            h.php, h.name, default.version
                        ),
                    );
                    default.clone()
                })
            };
            host_map.insert(h.name.clone(), php::pool_name(&st.version));
            if !wanted.iter().any(|w| w.version == st.version) {
                wanted.push(st);
            }
        }
        if phpmyadmin::find_dir().is_some() && !wanted.iter().any(|w| w.version == default.version) {
            wanted.push(default);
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
                "PHP {} started ({} workers, ports {}-{})",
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
        // wait until they accept connections
        let deadline = Instant::now() + Duration::from_secs(8);
        for pool in &mut self.pools {
            for (i, port) in pool.plan.ports.iter().enumerate() {
                while !port_open(*port) {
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
                            anyhow::bail!("php-cgi (PHP {}) exited immediately ({st}). Is the Visual C++ Redistributable installed?\n{}", pool.plan.version, out.trim());
                        }
                    }
                    if Instant::now() > deadline {
                        anyhow::bail!(
                            "PHP {} worker on port {port} did not start in time",
                            pool.plan.version
                        );
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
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
            anyhow::bail!("Port {} is already in use (IIS, Skype, another Apache/XAMPP?). Stop that program or change the HTTP port in Settings.", self.settings.http_port);
        }
        if use_ssl && !port_free(self.settings.https_port) {
            anyhow::bail!(
                "Port {} is already in use. Stop that program or change the HTTPS port in Settings.",
                self.settings.https_port
            );
        }

        // folders for every site
        for h in self.settings.enabled_hosts() {
            if !h.docroot.exists() {
                crate::sites::create_site_folder(&h.docroot, &h.name)?;
            }
        }

        // certificates
        let mut certs_map = HashMap::new();
        if use_ssl {
            if certs::ensure_ca()? {
                self.log("Created a new local certificate authority. Press 'Trust certificate' in Settings so browsers accept HTTPS.");
            }
            for h in self.settings.enabled_hosts().filter(|h| h.ssl) {
                let pair = certs::ensure_host_cert(&h.all_names())
                    .with_context(|| format!("creating certificate for {}", h.name))?;
                certs_map.insert(h.name.clone(), pair);
            }
        }

        self.sync_hosts();

        let (plans, host_map) = self.plan_pools()?;
        let pool_plans: Vec<PoolPlan> = plans.iter().map(|(p, _)| p.clone()).collect();
        self.start_pools(plans)?;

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
        let pma_arg = pma_dir.as_deref().map(|d| (d, default_php_ver.as_str()));

        let conf = apache::generate(
            &self.settings,
            &apache,
            &pool_plans,
            &host_map,
            &certs_map,
            pma_arg,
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

        // wait for the port
        let deadline = Instant::now() + Duration::from_secs(15);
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
                anyhow::bail!("Apache did not open port {} in time", self.settings.http_port);
            }
            std::thread::sleep(Duration::from_millis(150));
        }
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
        self.stop_pools();
        let mut s = self.shared.lock().unwrap();
        if s.apache.is_active() {
            s.apache = State::Stopped;
        }
        s.apache_version = None;
        drop(s);
        self.ctx.request_repaint();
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
            anyhow::bail!("Port {} is already in use (another MySQL running as a Windows service?). Stop it or change the MySQL port in Settings.", self.settings.mysql_port);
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
        drop(s);
        self.ctx.request_repaint();
    }
}
