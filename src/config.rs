//! Persistent settings (`settings.json`).

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{netinfo, paths};

/// Special `lan_default_host` value meaning `http://<LAN-IP>/` and `https://<LAN-IP>/`
/// display the built-in Nivora LAN Portal listing ALL active sites & 1-click HTTPS/client setup.
pub const LAN_PORTAL_HOST: &str = "__portal__";

fn default_true() -> bool {
    true
}
fn default_lan_port_base() -> u16 {
    8441
}
fn default_dns_port() -> u16 {
    53
}
fn default_lan_host() -> String {
    LAN_PORTAL_HOST.into()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Lang {
    #[default]
    Th,
    En,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum HostKind {
    #[default]
    PhpStatic,
    Python,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PythonPreset {
    #[default]
    Auto,
    Script,
    FastApi,
    Flask,
    Django,
    Streamlit,
    Custom,
}

impl PythonPreset {
    pub fn label(self) -> &'static str {
        match self {
            PythonPreset::Auto => "Auto (ตรวจจับอัตโนมัติ: .venv / .deps / Flask / run.py)",
            PythonPreset::Script => "Python Script (.venv + python run.py)",
            PythonPreset::FastApi => "FastAPI / Uvicorn (-m uvicorn main:app)",
            PythonPreset::Flask => "Flask (-m flask --app app.py run)",
            PythonPreset::Django => "Django (manage.py runserver)",
            PythonPreset::Streamlit => "Streamlit (-m streamlit run app.py)",
            PythonPreset::Custom => "Custom Command (กำหนดคำสั่งเอง / วางจาก cmd, PowerShell)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PythonApp {
    /// URL path mounted to this Python app (`"/"` = whole domain, or `"/api"`, `"/xxxxx"`).
    pub mount_path: String,
    /// When mounted on a sub-path like `/xxxxx`, strip `/xxxxx` before forwarding to Python
    /// (so `@app.get("/")` in Python responds at `myproject.test/xxxxx/`).
    pub strip_prefix: bool,
    /// Internal loopback port on `127.0.0.1` (`0` = auto-assign from `python_base_port`).
    pub port: u16,
    /// Specific Python version, or empty = Auto (`.venv` in project folder, else default Python).
    pub python_version: String,
    pub preset: PythonPreset,
    /// Script / module / custom args (e.g. `app.py`, `main:app`, `server.py --port {port}`).
    pub entry: String,
    /// Start this Python app automatically whenever Nivora starts servers.
    pub auto_start: bool,
    /// Extra `KEY=VALUE` environment variables (one per line).
    pub env_vars: String,
}

impl Default for PythonApp {
    fn default() -> Self {
        PythonApp {
            mount_path: "/".into(),
            strip_prefix: false,
            port: 0,
            python_version: String::new(),
            preset: PythonPreset::Auto,
            entry: String::new(),
            auto_start: true,
            env_vars: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Host {
    /// Main host name, e.g. `www.mywebsite.test` or `myshop.localhost`.
    pub name: String,
    /// Extra names served by the same site, e.g. `mywebsite.test`.
    pub aliases: Vec<String>,
    pub docroot: PathBuf,
    pub kind: HostKind,
    /// PHP version for this host; empty = use the default PHP version.
    pub php: String,
    /// Python application settings (used when `kind == HostKind::Python`).
    pub python: PythonApp,
    pub ssl: bool,
    /// Redirect HTTP requests to HTTPS automatically when `ssl` is enabled.
    pub force_https: bool,
    /// Dedicated LAN port (`0` = auto-assign when `Settings::lan_multi_ports` is enabled)
    /// so every site can also be opened directly via `https://<LAN-IP>:<port>/` without DNS.
    pub lan_port: u16,
    /// Optional real/commercial/Let's Encrypt SSL certificate PEM (`.crt` / `fullchain.pem`).
    /// When set alongside `custom_ssl_key`, browsers trust HTTPS with zero client CA install!
    #[serde(default)]
    pub custom_ssl_cert: PathBuf,
    /// Private key PEM (`.key` / `privkey.pem`) matching `custom_ssl_cert`.
    #[serde(default)]
    pub custom_ssl_key: PathBuf,
    pub enabled: bool,
}

impl Default for Host {
    fn default() -> Self {
        Host {
            name: String::new(),
            aliases: Vec::new(),
            docroot: PathBuf::new(),
            kind: HostKind::PhpStatic,
            php: String::new(),
            python: PythonApp::default(),
            ssl: false,
            force_https: false,
            lan_port: 0,
            custom_ssl_cert: PathBuf::new(),
            custom_ssl_key: PathBuf::new(),
            enabled: true,
        }
    }
}

impl Host {
    pub fn is_python(&self) -> bool {
        self.kind == HostKind::Python
    }

    pub fn has_custom_ssl(&self) -> bool {
        !self.custom_ssl_cert.as_os_str().is_empty()
            && !self.custom_ssl_key.as_os_str().is_empty()
            && self.custom_ssl_cert.is_file()
            && self.custom_ssl_key.is_file()
    }

    pub fn all_names(&self) -> Vec<String> {
        let mut v = vec![self.name.clone()];
        for a in &self.aliases {
            if !a.is_empty() && !v.iter().any(|x| x.eq_ignore_ascii_case(a)) {
                v.push(a.clone());
            }
        }
        v
    }

    pub fn mount_suffix(&self) -> String {
        if self.is_python() {
            let m = crate::python::normalize_mount_path(&self.python.mount_path);
            if m == "/" {
                "/".to_string()
            } else {
                format!("{m}/")
            }
        } else {
            "/".to_string()
        }
    }

    pub fn url(&self, https: bool, http_port: u16, https_port: u16) -> String {
        let suffix = self.mount_suffix();
        if https {
            if https_port == 443 {
                format!("https://{}{suffix}", self.name)
            } else {
                format!("https://{}:{}{suffix}", self.name, https_port)
            }
        } else if http_port == 80 {
            format!("http://{}{suffix}", self.name)
        } else {
            format!("http://{}:{}{suffix}", self.name, http_port)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub lang: Lang,
    /// `false` (default) = Clean high-contrast Light Mode (`โทนสว่าง`); `true` = Dark Mode.
    #[serde(default)]
    pub ui_dark_mode: bool,
    pub apache_version: String,
    pub mysql_version: String,
    pub default_php: String,
    pub default_python: String,

    pub http_port: u16,
    pub https_port: u16,
    pub mysql_port: u16,
    /// php-cgi FastCGI workers listen on ports starting here.
    pub php_base_port: u16,
    /// Number of php-cgi processes per PHP version (concurrent PHP requests).
    pub php_workers: u8,
    pub php_timezone: String,
    /// Managed Python web apps listen on internal ports starting here.
    pub python_base_port: u16,

    /// Listen on all network interfaces (allow other devices on the LAN).
    pub listen_lan: bool,
    /// Which host (or `LAN_PORTAL_HOST` = `"__portal__"`) answers when another LAN device
    /// opens `http://<LAN-IP>/` or `https://<LAN-IP>/` directly by IP.
    #[serde(default = "default_lan_host")]
    pub lan_default_host: String,
    /// Automatically assign a dedicated LAN port (`8441`, `8442`, ...) to every enabled host
    /// so all sites work directly via `<LAN-IP>:<port>` even on offline LANs with no DNS.
    #[serde(default = "default_true")]
    pub lan_multi_ports: bool,
    #[serde(default = "default_lan_port_base")]
    pub lan_port_base: u16,
    /// Run Nivora's built-in LAN DNS Server (`0.0.0.0:53` UDP/TCP) when `listen_lan` is active
    /// so LAN devices/routers pointing DNS to this server resolve `*.test` domains automatically.
    #[serde(default = "default_true")]
    pub lan_dns_enabled: bool,
    #[serde(default = "default_dns_port")]
    pub lan_dns_port: u16,
    #[serde(default)]
    pub lan_portal_migrated: bool,

    pub mysql_root_password: String,
    /// Log into phpMyAdmin automatically as `root` (false = show cookie login page).
    pub pma_auto_login: bool,
    pub start_on_launch: bool,
    /// Write host names into the Windows hosts file.
    pub manage_hosts_file: bool,

    pub sites_root: PathBuf,
    pub extra_stack_paths: Vec<PathBuf>,
    pub hosts: Vec<Host>,
}

impl Default for Settings {
    fn default() -> Self {
        let sites = paths::default_sites_root();
        Settings {
            lang: Lang::Th,
            ui_dark_mode: false,
            apache_version: String::new(),
            mysql_version: String::new(),
            default_php: String::new(),
            default_python: String::new(),
            http_port: 80,
            https_port: 443,
            mysql_port: 3306,
            php_base_port: 9100,
            php_workers: 8,
            php_timezone: "Asia/Bangkok".into(),
            python_base_port: 5100,
            listen_lan: false,
            lan_default_host: LAN_PORTAL_HOST.into(),
            lan_multi_ports: true,
            lan_port_base: 8441,
            lan_dns_enabled: true,
            lan_dns_port: 53,
            lan_portal_migrated: true,
            mysql_root_password: "root".into(),
            pma_auto_login: true,
            start_on_launch: false,
            manage_hosts_file: true,
            hosts: vec![Host {
                name: "localhost".into(),
                docroot: sites.clone(),
                ssl: true,
                ..Default::default()
            }],
            sites_root: sites,
            extra_stack_paths: Vec::new(),
        }
    }
}

impl Settings {
    pub fn load() -> Settings {
        let mut s: Settings = std::fs::read_to_string(paths::settings_file())
            .ok()
            .and_then(|txt| serde_json::from_str(&txt).ok())
            .unwrap_or_default();
        if !s.lan_portal_migrated {
            s.lan_portal_migrated = true;
            if s.lan_default_host.is_empty() || s.lan_default_host == "localhost" {
                s.lan_default_host = LAN_PORTAL_HOST.into();
            }
            let _ = s.save();
        }
        s
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = paths::settings_file();
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn enabled_hosts(&self) -> impl Iterator<Item = &Host> {
        self.hosts.iter().filter(|h| h.enabled)
    }

    pub fn any_ssl(&self) -> bool {
        self.enabled_hosts().any(|h| h.ssl)
            || (self.listen_lan && self.lan_default_host == LAN_PORTAL_HOST)
    }

    pub fn needs_local_ca(&self) -> bool {
        self.enabled_hosts().any(|h| h.ssl && !h.has_custom_ssl())
            || (self.listen_lan && self.lan_default_host == LAN_PORTAL_HOST)
    }

    /// All domain names for a host including its automatic `www.` / bare companion
    /// (e.g. `www.mywebsite.test` <-> `mywebsite.test`) and automatic organizational LAN mDNS
    /// `.local` alias (e.g. `mywebsite.local`) if no other host explicitly claims it.
    pub fn effective_host_names(&self, host: &Host) -> Vec<String> {
        let mut names = host.all_names();
        let mut extra = Vec::new();
        if let Some(comp) = netinfo::companion_domain(&host.name) {
            extra.push(comp);
        }
        if let Some(mdns_name) = netinfo::host_mdns_alias(&host.name) {
            extra.push(mdns_name);
        }
        for cand in extra {
            let claimed_elsewhere = self.hosts.iter().any(|other| {
                other.name != host.name
                    && other
                        .all_names()
                        .iter()
                        .any(|n| n.eq_ignore_ascii_case(&cand))
            });
            if !claimed_elsewhere && !names.iter().any(|n| n.eq_ignore_ascii_case(&cand)) {
                names.push(cand);
            }
        }
        names
    }

    /// Assign a deterministic, conflict-free internal port for a Python host.
    pub fn effective_python_port(&self, host_name: &str) -> u16 {
        let mut used = Vec::new();
        for h in &self.hosts {
            if h.is_python() && h.python.port != 0 {
                if h.name == host_name {
                    return h.python.port;
                }
                used.push(h.python.port);
            }
        }
        let mut candidate = self.python_base_port.max(1025);
        for h in &self.hosts {
            if !h.is_python() || h.python.port != 0 {
                continue;
            }
            while used.contains(&candidate) {
                candidate += 1;
            }
            if h.name == host_name {
                return candidate;
            }
            used.push(candidate);
            candidate += 1;
        }
        candidate
    }

    /// Configured or auto-assigned dedicated LAN IP ports (`host.name -> port`) when `listen_lan` is active.
    pub fn configured_lan_ports(&self) -> HashMap<String, u16> {
        let mut map = HashMap::new();
        if !self.listen_lan {
            return map;
        }
        let mut reserved = vec![self.http_port, self.https_port, self.mysql_port, 47_831];
        for h in self.enabled_hosts() {
            if h.is_python() {
                let py_p = self.effective_python_port(&h.name);
                if !reserved.contains(&py_p) {
                    reserved.push(py_p);
                }
            }
        }
        for h in self.enabled_hosts() {
            if h.lan_port != 0 && !reserved.contains(&h.lan_port) {
                reserved.push(h.lan_port);
                map.insert(h.name.clone(), h.lan_port);
            }
        }
        if !self.lan_multi_ports {
            return map;
        }
        let mut next = self.lan_port_base.max(1025);
        // Put non-localhost custom hosts first (8441, 8442...), then localhost
        let mut ordered: Vec<&Host> = self.enabled_hosts().collect();
        ordered.sort_by_key(|h| if h.name == "localhost" { 1 } else { 0 });
        for h in ordered {
            if map.contains_key(&h.name) {
                continue;
            }
            while reserved.contains(&next) {
                next = next.saturating_add(1);
            }
            reserved.push(next);
            map.insert(h.name.clone(), next);
            next = next.saturating_add(1);
        }
        map
    }
}

/// Valid DNS-ish host name: letters, digits, '-', '.', no leading/trailing dot/dash.
pub fn valid_hostname(s: &str) -> bool {
    if s.is_empty() || s.len() > 253 {
        return false;
    }
    s.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hostnames() {
        assert!(valid_hostname("myshop.test"));
        assert!(valid_hostname("www.mywebsite.test"));
        assert!(valid_hostname("localhost"));
        assert!(!valid_hostname("bad_name.test"));
        assert!(!valid_hostname("-x.test"));
        assert!(!valid_hostname("a..b"));
    }
}
