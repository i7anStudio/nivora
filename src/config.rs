//! Persistent settings (`settings.json`).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::paths;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Lang {
    #[default]
    Th,
    En,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Host {
    /// Main host name, e.g. `myshop.test`.
    pub name: String,
    /// Extra names served by the same site, e.g. `www.myshop.test`.
    pub aliases: Vec<String>,
    pub docroot: PathBuf,
    /// PHP version for this host; empty = use the default PHP version.
    pub php: String,
    pub ssl: bool,
    /// Redirect HTTP requests to HTTPS automatically when `ssl` is enabled.
    pub force_https: bool,
    pub enabled: bool,
}

impl Default for Host {
    fn default() -> Self {
        Host {
            name: String::new(),
            aliases: Vec::new(),
            docroot: PathBuf::new(),
            php: String::new(),
            ssl: false,
            force_https: false,
            enabled: true,
        }
    }
}

impl Host {
    pub fn all_names(&self) -> Vec<String> {
        let mut v = vec![self.name.clone()];
        for a in &self.aliases {
            if !a.is_empty() && !v.contains(a) {
                v.push(a.clone());
            }
        }
        v
    }

    pub fn url(&self, https: bool, http_port: u16, https_port: u16) -> String {
        if https {
            if https_port == 443 {
                format!("https://{}/", self.name)
            } else {
                format!("https://{}:{}/", self.name, https_port)
            }
        } else if http_port == 80 {
            format!("http://{}/", self.name)
        } else {
            format!("http://{}:{}/", self.name, http_port)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub lang: Lang,
    pub apache_version: String,
    pub mysql_version: String,
    pub default_php: String,

    pub http_port: u16,
    pub https_port: u16,
    pub mysql_port: u16,
    /// php-cgi FastCGI workers listen on ports starting here.
    pub php_base_port: u16,
    /// Number of php-cgi processes per PHP version (concurrent PHP requests).
    pub php_workers: u8,
    pub php_timezone: String,

    /// Listen on all network interfaces (allow other devices on the LAN).
    pub listen_lan: bool,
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
            apache_version: String::new(),
            mysql_version: String::new(),
            default_php: String::new(),
            http_port: 80,
            https_port: 443,
            mysql_port: 3306,
            php_base_port: 9100,
            php_workers: 4,
            php_timezone: "Asia/Bangkok".into(),
            listen_lan: false,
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
        std::fs::read_to_string(paths::settings_file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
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
        assert!(valid_hostname("localhost"));
        assert!(!valid_hostname("bad_name.test"));
        assert!(!valid_hostname("-x.test"));
        assert!(!valid_hostname("a..b"));
    }
}
