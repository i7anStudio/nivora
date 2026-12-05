//! PHP: per-version php.ini and FastCGI worker processes (php-cgi.exe).
//!
//! Apache talks to PHP through mod_proxy_fcgi, so *any* PHP build (NTS or TS) works
//! and every host can use a different PHP version at the same time.

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::{Child, Stdio};

use crate::config::Settings;
use crate::paths;
use crate::process::hidden;
use crate::stacks::Stack;

const WANTED_EXTENSIONS: &[&str] = &[
    "bz2",
    "curl",
    "exif",
    "fileinfo",
    "gd",
    "gettext",
    "intl",
    "mbstring",
    "mysqli",
    "openssl",
    "pdo_mysql",
    "pdo_sqlite",
    "sodium",
    "sqlite3",
    "zip",
    "xsl",
];

pub fn ini_path(stack: &Stack) -> PathBuf {
    paths::conf_dir().join("php").join(&stack.version).join("php.ini")
}

/// Name of the Apache balancer for this PHP version, e.g. `php860`.
pub fn pool_name(version: &str) -> String {
    let digits: String = version.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!("php{}", digits.to_lowercase())
}

/// Create the php.ini for this version if it does not exist yet. User edits are kept.
pub fn ensure_ini(stack: &Stack, settings: &Settings) -> anyhow::Result<PathBuf> {
    let p = ini_path(stack);
    if !p.exists() {
        write_ini(stack, settings)?;
    }
    Ok(p)
}

/// (Re)generate php.ini from the version's template.
pub fn write_ini(stack: &Stack, settings: &Settings) -> anyhow::Result<PathBuf> {
    let p = ini_path(stack);
    std::fs::create_dir_all(p.parent().unwrap())?;
    std::fs::write(&p, build_ini(stack, settings))?;
    Ok(p)
}

fn build_ini(stack: &Stack, settings: &Settings) -> String {
    let template = ["php.ini-development", "php.ini-production", "php.ini"]
        .iter()
        .find_map(|f| std::fs::read_to_string(stack.path.join(f)).ok())
        .unwrap_or_else(|| "[PHP]\n".to_string());

    // extensions already enabled in the template
    let mut active: HashSet<String> = HashSet::new();
    for line in template.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("extension") {
            let rest = rest.trim_start();
            if let Some(v) = rest.strip_prefix('=') {
                let name = v
                    .trim()
                    .trim_matches('"')
                    .trim_start_matches("php_")
                    .trim_end_matches(".dll");
                active.insert(name.to_lowercase());
            }
        }
    }

    let ext_dir = stack.path.join("ext");
    let tmp = paths::tmp_dir();
    let logs = paths::logs_dir();
    let mut s = template;
    s.push_str("\r\n\r\n; ---------------------------------------------------------------\r\n");
    s.push_str("; Nivora settings (later values override the ones above).\r\n");
    s.push_str("; You can edit this file; use 'Reset php.ini' in Nivora to regenerate.\r\n");
    s.push_str("; ---------------------------------------------------------------\r\n[PHP]\r\n");
    s.push_str(&format!("extension_dir = \"{}\"\r\n", paths::slash(&ext_dir)));
    for ext in WANTED_EXTENSIONS {
        if !active.contains(*ext) && ext_dir.join(format!("php_{ext}.dll")).exists() {
            s.push_str(&format!("extension={ext}\r\n"));
        }
    }
    let lines = [
        "memory_limit = 512M".to_string(),
        "max_execution_time = 300".into(),
        "max_input_time = 300".into(),
        "max_input_vars = 5000".into(),
        "upload_max_filesize = 256M".into(),
        "post_max_size = 256M".into(),
        "display_errors = On".into(),
        "display_startup_errors = On".into(),
        "error_reporting = E_ALL".into(),
        "log_errors = On".into(),
        format!(
            "error_log = \"{}\"",
            paths::slash(&logs.join(format!("php_{}_error.log", stack.version)))
        ),
        format!("upload_tmp_dir = \"{}\"", paths::slash(&tmp)),
        format!("session.save_path = \"{}\"", paths::slash(&tmp)),
        format!("sys_temp_dir = \"{}\"", paths::slash(&tmp)),
        "cgi.fix_pathinfo = 1".into(),
        "[Date]".into(),
        format!("date.timezone = \"{}\"", settings.php_timezone),
        "[opcache]".into(),
        "opcache.enable = 1".into(),
        "opcache.validate_timestamps = 1".into(),
        "opcache.revalidate_freq = 0".into(),
    ];
    for l in lines {
        s.push_str(&l);
        s.push_str("\r\n");
    }
    s
}

/// Start one php-cgi FastCGI worker on 127.0.0.1:port.
pub fn spawn_worker(stack: &Stack, ini: &std::path::Path, port: u16) -> std::io::Result<Child> {
    let existing_path = std::env::var_os("PATH").unwrap_or_default();
    let mut new_path = std::ffi::OsString::from(&stack.path);
    new_path.push(";");
    new_path.push(existing_path);

    let err_log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths::logs_dir().join(format!("php_{}_error.log", stack.version)))
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());

    hidden(stack.php_cgi())
        .arg("-c")
        .arg(ini)
        .arg("-b")
        .arg(format!("127.0.0.1:{port}"))
        .env("PATH", new_path)
        .env("PHP_FCGI_MAX_REQUESTS", "100000")
        .env("PHPRC", ini.parent().unwrap_or(&stack.path))
        .env_remove("PHP_FCGI_CHILDREN")
        .current_dir(&stack.path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(err_log)
        .spawn()
}
