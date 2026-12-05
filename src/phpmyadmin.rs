//! phpMyAdmin discovery, automatic configuration (`config.inc.php` + `.user.ini`),
//! one-click online download, and `.zip` import.

use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::config::{Lang, Settings};
use crate::paths::{self, slash};
use crate::process::{hidden, run_capture};

const OFFICIAL_LATEST_URL: &str = "https://www.phpmyadmin.net/downloads/phpMyAdmin-latest-all-languages.zip";

pub fn is_pma_dir(dir: &Path) -> bool {
    dir.join("index.php").is_file()
        && (dir.join("config.sample.inc.php").is_file()
            || dir.join("libraries").is_dir()
            || dir.join("src").is_dir() && dir.join("js").is_dir() && dir.join("themes").is_dir())
}

/// Locate an installed phpMyAdmin directory.
/// Checks:
/// 1. `<data>/phpmyadmin` (user-installed or updated via Nivora)
/// 2. `<exe>/phpmyadmin` or `<exe>/stacks/phpmyadmin` (bundled by installer)
/// 3. `<workspace>/phpmyadmin` (development mode)
pub fn find_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = vec![paths::data_dir().join("phpmyadmin")];

    let mut start_dirs = vec![paths::exe_dir()];
    if let Ok(cwd) = std::env::current_dir() {
        start_dirs.push(cwd);
    }
    for start in start_dirs {
        let mut dir = Some(start);
        let mut depth = 0;
        while let Some(d) = dir {
            candidates.push(d.join("phpmyadmin"));
            candidates.push(d.join("stacks").join("phpmyadmin"));
            if let Ok(rd) = std::fs::read_dir(d.join("stacks").join("phpmyadmin")) {
                for entry in rd.flatten() {
                    candidates.push(entry.path());
                }
            }
            depth += 1;
            if depth > 6 {
                break;
            }
            dir = d.parent().map(Path::to_path_buf);
        }
    }

    candidates.into_iter().find(|p| is_pma_dir(p))
}

/// Read phpMyAdmin version from `README` or `composer.json` if available.
pub fn read_version(dir: &Path) -> Option<String> {
    if let Ok(readme) = std::fs::read_to_string(dir.join("README")) {
        for line in readme.lines().take(12) {
            let t = line.trim();
            if let Some(v) = t.strip_prefix("Version ") {
                if !v.trim().is_empty() {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    if let Ok(comp) = std::fs::read_to_string(dir.join("composer.json")) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&comp) {
            if let Some(v) = val.get("version").and_then(|v| v.as_str()) {
                return Some(v.to_string());
            }
        }
    }
    Some("installed".into())
}

/// URL to open `/phpmyadmin/` in the browser.
pub fn url(settings: &Settings) -> String {
    if settings.http_port == 80 {
        "http://localhost/phpmyadmin/".to_string()
    } else {
        format!("http://localhost:{}/phpmyadmin/", settings.http_port)
    }
}

/// Persistent 32-character secret required by phpMyAdmin for cookie encryption.
fn blowfish_secret() -> String {
    let secret_file = paths::conf_dir().join("pma_blowfish.secret");
    if let Ok(s) = std::fs::read_to_string(&secret_file) {
        let t = s.trim();
        if t.len() >= 32 {
            return t[..32].to_string();
        }
    }
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    let pid = std::process::id() as u128;
    let raw = format!(
        "{:016x}{:016x}",
        nanos as u64,
        (nanos >> 32) as u64 ^ (pid as u64)
    );
    let secret = raw[..32].to_string();
    let _ = std::fs::create_dir_all(paths::conf_dir());
    let _ = std::fs::write(&secret_file, &secret);
    secret
}

fn php_quote(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

/// Write `config.inc.php` and `.user.ini` into phpMyAdmin so it connects to Nivora's
/// active MySQL port & credentials and runs cleanly on modern PHP 8.x+ without deprecation noise.
pub fn configure(pma_dir: &Path, settings: &Settings) -> anyhow::Result<()> {
    let pma_tmp = paths::tmp_dir().join("phpmyadmin");
    std::fs::create_dir_all(&pma_tmp)?;

    let lang = match settings.lang {
        Lang::Th => "th",
        Lang::En => "en",
    };
    let secret = blowfish_secret();
    let auth_block = if settings.pma_auto_login {
        format!(
            "$cfg['Servers'][$i]['auth_type'] = 'config';\r\n\
             $cfg['Servers'][$i]['user'] = 'root';\r\n\
             $cfg['Servers'][$i]['password'] = '{}';\r\n",
            php_quote(&settings.mysql_root_password)
        )
    } else {
        "$cfg['Servers'][$i]['auth_type'] = 'cookie';\r\n".to_string()
    };

    let config_php = format!(
        "<?php\r\n\
         // Generated automatically by Nivora — regenerated when servers start.\r\n\
         @error_reporting(E_ALL & ~E_DEPRECATED & ~E_USER_DEPRECATED & ~E_NOTICE);\r\n\
         @ini_set('display_errors', '0');\r\n\r\n\
         $cfg['blowfish_secret'] = '{secret}';\r\n\
         $cfg['TempDir'] = '{tmp}';\r\n\
         $cfg['UploadDir'] = '';\r\n\
         $cfg['SaveDir'] = '';\r\n\
         $cfg['SendErrorReports'] = 'never';\r\n\
         $cfg['DefaultLang'] = '{lang}';\r\n\
         $cfg['ServerDefault'] = 1;\r\n\r\n\
         $i = 1;\r\n\
         $cfg['Servers'][$i]['host'] = '127.0.0.1';\r\n\
         $cfg['Servers'][$i]['port'] = '{port}';\r\n\
         $cfg['Servers'][$i]['compress'] = false;\r\n\
         $cfg['Servers'][$i]['AllowNoPassword'] = true;\r\n\
         {auth_block}",
        secret = php_quote(&secret),
        tmp = slash(&pma_tmp),
        lang = lang,
        port = settings.mysql_port,
        auth_block = auth_block,
    );

    let user_ini = "\
; Generated by Nivora so phpMyAdmin runs cleanly on PHP 8.4/8.5/8.6+
display_errors = Off
display_startup_errors = Off
error_reporting = E_ALL & ~E_DEPRECATED & ~E_USER_DEPRECATED & ~E_NOTICE
upload_max_filesize = 512M
post_max_size = 512M
max_execution_time = 600
memory_limit = 512M
";

    std::fs::write(pma_dir.join("config.inc.php"), config_php)
        .with_context(|| format!("writing {}\\config.inc.php", pma_dir.display()))?;
    let _ = std::fs::write(pma_dir.join(".user.ini"), user_ini);
    Ok(())
}

/// Download the latest official phpMyAdmin `.zip` from phpmyadmin.net and install it
/// into `<data>/phpmyadmin`.
pub fn download_and_install() -> anyhow::Result<(PathBuf, String)> {
    let zip = paths::tmp_dir().join("phpmyadmin-latest.zip");
    std::fs::create_dir_all(paths::tmp_dir())?;
    let _ = std::fs::remove_file(&zip);

    let (ok, out) = run_capture(
        hidden("curl.exe")
            .args(["-L", "-f", "-sS", OFFICIAL_LATEST_URL, "-o"])
            .arg(&zip),
    )?;
    if !ok || !zip.exists() {
        anyhow::bail!(
            "Failed to download phpMyAdmin from {OFFICIAL_LATEST_URL}:\n{}",
            out.trim()
        );
    }
    let res = install_from_zip(&zip);
    let _ = std::fs::remove_file(&zip);
    res
}

/// Extract a `phpMyAdmin-*.zip` archive into `<data>/phpmyadmin`.
pub fn install_from_zip(zip_path: &Path) -> anyhow::Result<(PathBuf, String)> {
    let stage = paths::tmp_dir().join(format!(
        "pma_import_{}",
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir_all(&stage)?;

    let (ok, out) = run_capture(hidden("tar.exe").arg("-xf").arg(zip_path).arg("-C").arg(&stage))?;
    if !ok {
        let _ = std::fs::remove_dir_all(&stage);
        anyhow::bail!("Failed to extract phpMyAdmin zip:\n{}", out.trim());
    }

    let pma_src = find_pma_in_dir(&stage).ok_or_else(|| {
        let _ = std::fs::remove_dir_all(&stage);
        anyhow::anyhow!("Archive does not contain phpMyAdmin")
    })?;

    let dest = paths::data_dir().join("phpmyadmin");
    if dest.exists() {
        let _ = std::fs::remove_dir_all(&dest);
    }
    if std::fs::rename(&pma_src, &dest).is_err() {
        copy_dir(&pma_src, &dest)?;
    }
    let _ = std::fs::remove_dir_all(&stage);
    let ver = read_version(&dest).unwrap_or_else(|| "installed".into());
    Ok((dest, ver))
}

pub fn find_pma_in_dir(dir: &Path) -> Option<PathBuf> {
    if is_pma_dir(dir) {
        return Some(dir.to_path_buf());
    }
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() && is_pma_dir(&p) {
            return Some(p);
        }
    }
    None
}

fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}
