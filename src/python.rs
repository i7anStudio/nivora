//! Managed Python web application runner (FastAPI/Uvicorn, Flask, Django, Streamlit, or custom script).
//!
//! Spawns Python web apps directly in the background (no external terminal needed),
//! auto-detects project `.venv`, captures logs to `<data>/logs/python_<host>.log`, and works
//! behind Apache's HTTP/HTTPS + WebSocket reverse proxy.

use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};

use anyhow::Context;

use crate::config::{Host, PythonPreset};
use crate::paths;
use crate::process::{hidden, run_capture};
use crate::stacks::{Inventory, Kind};

pub fn log_path(host_name: &str) -> PathBuf {
    let safe: String = host_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    paths::logs_dir().join(format!("python_{safe}.log"))
}

/// Check for a virtual environment inside the project directory (`.venv`, `venv`, `env`).
pub fn find_project_venv(docroot: &Path) -> Option<PathBuf> {
    for folder in [".venv", "venv", "env"] {
        let exe = docroot.join(folder).join("Scripts").join("python.exe");
        if exe.is_file() {
            return Some(exe);
        }
    }
    None
}

/// Resolve which `python.exe` to execute for `host`.
/// Priority:
/// 1. If `host.python.python_version` is empty ("Auto") and `<docroot>\.venv\Scripts\python.exe` exists -> use `.venv`!
/// 2. Selected or default Python version from `Inventory`.
/// 3. Fallback to project `.venv` if present.
pub fn resolve_interpreter(host: &Host, inv: &Inventory, default_python: &str) -> anyhow::Result<PathBuf> {
    if host.python.python_version.is_empty() {
        if let Some(venv_py) = find_project_venv(&host.docroot) {
            return Ok(venv_py);
        }
    }
    if let Some(st) = inv.pick(
        Kind::Python,
        if host.python.python_version.is_empty() {
            default_python
        } else {
            &host.python.python_version
        },
    ) {
        let exe = st.python_exe();
        if exe.is_file() {
            return Ok(exe);
        }
    }
    if let Some(venv_py) = find_project_venv(&host.docroot) {
        return Ok(venv_py);
    }
    anyhow::bail!(
        "No Python interpreter found for {}. Install Python (python.org) or register a Python folder in the Versions tab.",
        host.name
    )
}

/// Normalize URL mount path: `""` or `"/"` -> `"/"`; `"xxxxx"` -> `"/xxxxx"`; `"/api/"` -> `"/api"`.
pub fn normalize_mount_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return "/".to_string();
    }
    let with_lead = if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("/{trimmed}")
    };
    let clean = with_lead.trim_end_matches('/');
    if clean.is_empty() {
        "/".to_string()
    } else {
        clean.to_string()
    }
}

/// Build the CLI argument list passed to `python.exe` for `host` on `127.0.0.1:port`.
pub fn build_args(host: &Host, port: u16) -> Vec<String> {
    let entry = host.python.entry.trim();
    match host.python.preset {
        PythonPreset::Auto => auto_detect_args(&host.docroot, entry, port),
        PythonPreset::FastApi => {
            let target = if entry.is_empty() { "main:app" } else { entry };
            vec![
                "-m".into(),
                "uvicorn".into(),
                target.into(),
                "--host".into(),
                "127.0.0.1".into(),
                "--port".into(),
                port.to_string(),
            ]
        }
        PythonPreset::Flask => {
            let target = if entry.is_empty() { "app" } else { entry };
            vec![
                "-m".into(),
                "flask".into(),
                "--app".into(),
                target.into(),
                "run".into(),
                "--host".into(),
                "127.0.0.1".into(),
                "--port".into(),
                port.to_string(),
            ]
        }
        PythonPreset::Django => {
            let script = if entry.is_empty() { "manage.py" } else { entry };
            vec![
                script.into(),
                "runserver".into(),
                format!("127.0.0.1:{port}"),
                "--noreload".into(),
            ]
        }
        PythonPreset::Streamlit => {
            let script = if entry.is_empty() { "app.py" } else { entry };
            vec![
                "-m".into(),
                "streamlit".into(),
                "run".into(),
                script.into(),
                "--server.address".into(),
                "127.0.0.1".into(),
                "--server.port".into(),
                port.to_string(),
                "--server.headless".into(),
                "true".into(),
            ]
        }
        PythonPreset::Custom => {
            let expanded = if entry.is_empty() {
                "app.py".to_string()
            } else {
                entry.replace("{port}", &port.to_string())
            };
            split_args(&expanded)
        }
    }
}

fn auto_detect_args(docroot: &Path, entry: &str, port: u16) -> Vec<String> {
    if !entry.is_empty() {
        let replaced = entry.replace("{port}", &port.to_string());
        if replaced.contains(' ') || replaced.starts_with('-') {
            return split_args(&replaced);
        }
        if replaced.contains(':') {
            return vec![
                "-m".into(),
                "uvicorn".into(),
                replaced,
                "--host".into(),
                "127.0.0.1".into(),
                "--port".into(),
                port.to_string(),
            ];
        }
        return vec![replaced];
    }

    if docroot.join("manage.py").is_file() {
        return vec![
            "manage.py".into(),
            "runserver".into(),
            format!("127.0.0.1:{port}"),
            "--noreload".into(),
        ];
    }
    for (stem, file) in [("main", "main.py"), ("app", "app.py")] {
        let p = docroot.join(file);
        if let Ok(src) = std::fs::read_to_string(&p) {
            if src.contains("FastAPI(") || src.contains("Starlette(") {
                return vec![
                    "-m".into(),
                    "uvicorn".into(),
                    format!("{stem}:app"),
                    "--host".into(),
                    "127.0.0.1".into(),
                    "--port".into(),
                    port.to_string(),
                ];
            }
            if src.contains("Flask(") && !src.contains(".run(") {
                return vec![
                    "-m".into(),
                    "flask".into(),
                    "--app".into(),
                    stem.into(),
                    "run".into(),
                    "--host".into(),
                    "127.0.0.1".into(),
                    "--port".into(),
                    port.to_string(),
                ];
            }
            return vec![file.into()];
        }
    }
    vec!["app.py".into()]
}

pub fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in s.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Spawn the managed Python web server process in the background, logging stdout/stderr
/// to `<data>/logs/python_<host>.log`.
pub fn spawn_app(host: &Host, python_exe: &Path, port: u16) -> anyhow::Result<Child> {
    std::fs::create_dir_all(&host.docroot)?;
    let log_file = log_path(&host.name);
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_file)
        .with_context(|| format!("opening log {}", log_file.display()))?;
    let err = out.try_clone()?;

    let args = build_args(host, port);
    let py_dir = python_exe.parent().unwrap_or(&host.docroot);
    let existing_path = std::env::var_os("PATH").unwrap_or_default();
    let mut new_path = std::ffi::OsString::from(py_dir);
    new_path.push(";");
    new_path.push(py_dir.join("Scripts"));
    new_path.push(";");
    new_path.push(existing_path);

    let mount = normalize_mount_path(&host.python.mount_path);
    let mut cmd = hidden(python_exe);
    cmd.args(&args)
        .current_dir(&host.docroot)
        .env("PATH", new_path)
        .env("PORT", port.to_string())
        .env("HOST", "127.0.0.1")
        .env("NIVORA_HOST", &host.name)
        .env("NIVORA_MOUNT_PATH", &mount)
        .env("PYTHONUNBUFFERED", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);

    if let Some(scripts_parent) = py_dir.parent() {
        if py_dir.ends_with("Scripts") && scripts_parent.join("pyvenv.cfg").is_file() {
            cmd.env("VIRTUAL_ENV", scripts_parent);
        }
    }

    for line in host.python.env_vars.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = t.split_once('=') {
            let k = k.trim();
            let v = v.trim().trim_matches('"').trim_matches('\'');
            if !k.is_empty() {
                cmd.env(k, v);
            }
        }
    }

    cmd.spawn()
        .with_context(|| format!("spawning {} {}", python_exe.display(), args.join(" ")))
}

/// Create `.venv` in `docroot` (if absent) and install `requirements.txt` (or extra packages)
/// without needing an external terminal.
pub fn setup_venv_and_install(
    docroot: &Path,
    base_python: &Path,
    extra_packages: &str,
    host_name: &str,
) -> anyhow::Result<String> {
    std::fs::create_dir_all(docroot)?;
    let venv_dir = docroot.join(".venv");
    let venv_py = venv_dir.join("Scripts").join("python.exe");
    let mut summary = String::new();

    if !venv_py.is_file() {
        let (ok, out) = run_capture(
            hidden(base_python)
                .args(["-m", "venv", ".venv"])
                .current_dir(docroot),
        )?;
        append_to_log(host_name, &out);
        if !ok || !venv_py.is_file() {
            anyhow::bail!("Failed to create .venv:\n{}", out.trim());
        }
        summary.push_str("Created .venv. ");
    }

    let req = docroot.join("requirements.txt");
    if req.is_file() {
        let (ok, out) = run_capture(
            hidden(&venv_py)
                .args(["-m", "pip", "install", "-r", "requirements.txt"])
                .current_dir(docroot),
        )?;
        append_to_log(host_name, &out);
        if !ok {
            anyhow::bail!("pip install -r requirements.txt failed:\n{}", out.trim());
        }
        summary.push_str("Installed requirements.txt. ");
    }

    let pkgs: Vec<String> = split_args(extra_packages);
    if !pkgs.is_empty() {
        let mut cmd = hidden(&venv_py);
        cmd.args(["-m", "pip", "install"])
            .args(&pkgs)
            .current_dir(docroot);
        let (ok, out) = run_capture(&mut cmd)?;
        append_to_log(host_name, &out);
        if !ok {
            anyhow::bail!("pip install {} failed:\n{}", pkgs.join(" "), out.trim());
        }
        summary.push_str(&format!("Installed {}.", pkgs.join(", ")));
    }

    if summary.is_empty() {
        summary.push_str(".venv is ready (no requirements.txt found in project folder).");
    }
    Ok(summary)
}

fn append_to_log(host_name: &str, text: &str) {
    use std::io::Write;
    if text.trim().is_empty() {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path(host_name))
    {
        let _ = writeln!(f, "{}", text.trim());
    }
}
