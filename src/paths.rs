//! Well-known locations used by Nivora.
//!
//! * Installed mode (default): settings, generated configs, certificates, logs and
//!   MySQL data live in `%LOCALAPPDATA%\Nivora`.
//! * Portable mode: create an empty `portable.txt` next to `nivora.exe` and everything
//!   is stored in `<exe dir>\data` instead (handy for USB sticks or copying to another PC).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn is_portable() -> bool {
    exe_dir().join("portable.txt").exists()
}

pub fn data_dir() -> &'static Path {
    static D: OnceLock<PathBuf> = OnceLock::new();
    D.get_or_init(|| {
        if is_portable() {
            exe_dir().join("data")
        } else {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(exe_dir)
                .join("Nivora")
        }
    })
}

pub fn conf_dir() -> PathBuf {
    data_dir().join("conf")
}
pub fn logs_dir() -> PathBuf {
    data_dir().join("logs")
}
pub fn run_dir() -> PathBuf {
    data_dir().join("run")
}
pub fn certs_dir() -> PathBuf {
    data_dir().join("certs")
}
pub fn mysql_root() -> PathBuf {
    data_dir().join("mysql")
}
pub fn tmp_dir() -> PathBuf {
    data_dir().join("tmp")
}
pub fn portal_dir() -> PathBuf {
    data_dir().join("portal")
}
pub fn server_admin_script() -> PathBuf {
    data_dir().join("Nivora-Server-Admin-Setup.bat")
}
pub fn user_stacks_dir() -> PathBuf {
    data_dir().join("stacks")
}
pub fn settings_file() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn ensure_dirs() -> std::io::Result<()> {
    for d in [
        data_dir().to_path_buf(),
        conf_dir(),
        logs_dir(),
        run_dir(),
        certs_dir(),
        mysql_root(),
        tmp_dir(),
        portal_dir(),
        user_stacks_dir().join("apache"),
        user_stacks_dir().join("php"),
        user_stacks_dir().join("mysql"),
        user_stacks_dir().join("python"),
    ] {
        std::fs::create_dir_all(d)?;
    }
    Ok(())
}

/// Default folder that holds the websites (like MAMP's `htdocs`).
pub fn default_sites_root() -> PathBuf {
    if is_portable() {
        return exe_dir().join("htdocs");
    }
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir().to_path_buf())
        .join("Nivora")
        .join("htdocs")
}

/// Folders that are scanned for server versions ("stacks"):
/// 1. `<exe>/stacks` (bundled by the installer / portable package)
/// 2. Direct server folders next to `nivora.exe` (e.g. `Apache24`, `php`, `mysql`)
/// 3. During development (`Cargo.toml` in a parent folder): `<workspace>/stacks` and
///    direct server folders in `<workspace>` (e.g. `d:\dev\nivora\Apache24`, `php`, `mysql`)
/// 4. `<data>/stacks` (user-added / imported versions)
pub fn stack_search_roots() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut start_dirs = vec![exe_dir()];
    if let Ok(cwd) = std::env::current_dir() {
        start_dirs.push(cwd);
    }

    for start in start_dirs {
        let mut dir = Some(start);
        let mut depth = 0;
        while let Some(d) = dir {
            let s = d.join("stacks");
            if s.is_dir() {
                out.push(s);
            }
            if depth == 0 || d.join("Cargo.toml").is_file() {
                if let Ok(rd) = std::fs::read_dir(&d) {
                    for entry in rd.flatten() {
                        let p = entry.path();
                        if p.is_dir() && crate::stacks::detect_kind(&p).is_some() {
                            out.push(p);
                        }
                    }
                }
            }
            depth += 1;
            if depth > 6 {
                break;
            }
            dir = d.parent().map(Path::to_path_buf);
        }
    }

    out.push(user_stacks_dir());
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert(canon(p)));
    out
}

/// The preferred folder to drop or import new versions into (shown in the UI).
pub fn primary_stacks_dir() -> PathBuf {
    let exe_stacks = exe_dir().join("stacks");
    if exe_stacks.is_dir() && is_writable(&exe_stacks) {
        return exe_stacks;
    }
    user_stacks_dir()
}

fn is_writable(p: &Path) -> bool {
    let probe = p.join(".nivora_write_test");
    match std::fs::write(&probe, b"x") {
        Ok(_) => {
            let _ = std::fs::remove_file(probe);
            true
        }
        Err(_) => false,
    }
}

pub fn canon(p: &Path) -> String {
    std::fs::canonicalize(p)
        .unwrap_or_else(|_| p.to_path_buf())
        .to_string_lossy()
        .to_lowercase()
}

/// Path with forward slashes (what Apache / MySQL config files like best).
pub fn slash(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    s.strip_prefix("//?/").map(str::to_string).unwrap_or(s)
}
