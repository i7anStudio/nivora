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

/// Extracts any inline PowerShell/cmd env prefixes (e.g. `$env:PYTHONPATH = '.deps' python -m flask ...`)
/// from an `entry` string, returning `(env_pairs, remaining_tokens)`.
pub fn extract_inline_envs_and_tokens(raw: &str) -> (Vec<(String, String)>, Vec<String>) {
    let mut envs = Vec::new();
    let mut tokens = split_args(raw);

    loop {
        if tokens.is_empty() {
            break;
        }
        // Drop leading separators like `;` or `&&`
        if matches!(tokens[0].as_str(), ";" | "&&") {
            tokens.remove(0);
            continue;
        }
        let first_lower = tokens[0].to_ascii_lowercase();
        // Pattern 1: `$env:KEY = VALUE` (3 tokens) or `$env:KEY=VALUE` (1 token)
        if let Some(key_part) = tokens[0]
            .strip_prefix("$env:")
            .or_else(|| tokens[0].strip_prefix("$ENV:"))
        {
            if let Some((k, v)) = key_part.split_once('=') {
                let k = k.trim();
                let v = v.trim().trim_end_matches(';');
                if !k.is_empty() {
                    envs.push((k.to_string(), v.to_string()));
                }
                tokens.remove(0);
                continue;
            } else if tokens.get(1).map(|s| s == "=").unwrap_or(false) && tokens.len() >= 3 {
                let k = key_part.trim();
                let v = tokens[2].trim().trim_end_matches(';');
                if !k.is_empty() {
                    envs.push((k.to_string(), v.to_string()));
                }
                tokens.drain(..3);
                continue;
            }
        }
        // Pattern 2: `set KEY=VALUE`
        if first_lower == "set" && tokens.len() >= 2 {
            if let Some((k, v)) = tokens[1].split_once('=') {
                let k = k.trim();
                let v = v.trim().trim_end_matches(';');
                if !k.is_empty() {
                    envs.push((k.to_string(), v.to_string()));
                }
                tokens.drain(..2);
                continue;
            }
        }
        // Pattern 3: `KEY=VALUE` (POSIX / dotenv inline prefix, not a `-flag=val`)
        if !tokens[0].starts_with('-') && tokens[0].contains('=') {
            if let Some((k, v)) = tokens[0].split_once('=') {
                let k = k.trim();
                if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    envs.push((k.to_string(), v.trim().trim_end_matches(';').to_string()));
                    tokens.remove(0);
                    continue;
                }
            }
        }
        break;
    }

    (envs, tokens)
}

/// Build the CLI argument list passed to `python.exe` for `host` on `127.0.0.1:port`.
pub fn build_args(host: &Host, port: u16) -> Vec<String> {
    let entry = host.python.entry.trim();
    let (_, clean_tokens) = extract_inline_envs_and_tokens(entry);
    match host.python.preset {
        PythonPreset::Auto => auto_detect_args(&host.docroot, entry, port),
        PythonPreset::Script => {
            let expanded = if clean_tokens.is_empty() {
                if host.docroot.join("run.py").is_file() {
                    vec!["run.py".to_string()]
                } else {
                    vec!["app.py".to_string()]
                }
            } else {
                split_args(&entry.replace("{port}", &port.to_string()))
            };
            let (_, toks) = extract_inline_envs_and_tokens(&expanded.join(" "));
            normalize_command_args(toks, port)
        }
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
            if clean_tokens.len() > 1 || clean_tokens.first().map(|s| s.starts_with('-')).unwrap_or(false) {
                let expanded = entry.replace("{port}", &port.to_string());
                let (_, toks) = extract_inline_envs_and_tokens(&expanded);
                return normalize_command_args(toks, port);
            }
            let target = clean_tokens
                .first()
                .map(String::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("app.py");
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
                "--no-reload".into(),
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
            if entry.is_empty() {
                vec!["app.py".to_string()]
            } else {
                let expanded = entry.replace("{port}", &port.to_string());
                let (_, toks) = extract_inline_envs_and_tokens(&expanded);
                if toks.is_empty() {
                    vec!["app.py".to_string()]
                } else {
                    normalize_command_args(toks, port)
                }
            }
        }
    }
}

/// Strips optional `.venv\Scripts\activate &&` and leading `python` / `py` executable names
/// when a user pastes a full cmd/PowerShell snippet like `.venv\Scripts\activate && python run.py`.
fn strip_python_prefix(mut args: Vec<String>) -> Vec<String> {
    // Drop leading activation step if chained with `&&` or `;`
    if let Some(sep_idx) = args.iter().position(|a| a == "&&" || a == ";") {
        let head = args[..sep_idx].join(" ").to_ascii_lowercase();
        if head.contains("activate") {
            args.drain(..=sep_idx);
        }
    }
    if let Some(first) = args.first() {
        let lower = first.to_ascii_lowercase();
        let file_name = Path::new(&lower)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if matches!(file_name, "python" | "python.exe" | "python3" | "python3.exe" | "py" | "py.exe")
            && args.len() > 1
        {
            args.remove(0);
        }
    }
    args
}

/// Normalizes pasted commands like `python -m flask --app app.py run` and ensures
/// Flask/Uvicorn commands bind to `127.0.0.1:<port>` so Apache reverse proxy can reach them.
fn normalize_command_args(raw: Vec<String>, port: u16) -> Vec<String> {
    let mut args = strip_python_prefix(raw);
    let has_port_flag = args
        .iter()
        .any(|a| a == "--port" || a == "-p" || a.starts_with("--port=") || a == "--server.port");
    let has_host_flag = args
        .iter()
        .any(|a| a == "--host" || a == "-h" || a.starts_with("--host=") || a == "--server.address");

    let is_flask_run = args.windows(2).any(|w| w[0] == "-m" && w[1] == "flask")
        && args.iter().any(|a| a == "run");
    let is_uvicorn = args.windows(2).any(|w| w[0] == "-m" && w[1] == "uvicorn");

    if (is_flask_run || is_uvicorn) && !has_host_flag {
        args.push("--host".into());
        args.push("127.0.0.1".into());
    }
    if (is_flask_run || is_uvicorn) && !has_port_flag {
        args.push("--port".into());
        args.push(port.to_string());
    }
    if is_flask_run && !args.iter().any(|a| a == "--reload" || a == "--no-reload") {
        args.push("--no-reload".into());
    }
    args
}

fn auto_detect_args(docroot: &Path, entry: &str, port: u16) -> Vec<String> {
    if !entry.is_empty() {
        let replaced = entry.replace("{port}", &port.to_string());
        let (_, toks) = extract_inline_envs_and_tokens(&replaced);
        if toks.len() > 1 || toks.first().map(|s| s.starts_with('-')).unwrap_or(false) {
            return normalize_command_args(toks, port);
        }
        if let Some(single) = toks.into_iter().next() {
            if single.contains(':') {
                return vec![
                    "-m".into(),
                    "uvicorn".into(),
                    single,
                    "--host".into(),
                    "127.0.0.1".into(),
                    "--port".into(),
                    port.to_string(),
                ];
            }
            return vec![single];
        }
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
            // If `app.py` is just Nivora's auto-generated starter template and `run.py` exists,
            // run the user's `run.py` instead!
            if file == "app.py"
                && src.starts_with("# Starter Python web app created by Nivora")
                && docroot.join("run.py").is_file()
            {
                return vec!["run.py".into()];
            }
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
            if src.contains("Flask(") {
                return vec![
                    "-m".into(),
                    "flask".into(),
                    "--app".into(),
                    file.into(),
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
    if docroot.join("run.py").is_file() {
        return vec!["run.py".into()];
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
        .env("FLASK_RUN_PORT", port.to_string())
        .env("FLASK_RUN_HOST", "127.0.0.1")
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

    let mut pythonpath_parts: Vec<PathBuf> = Vec::new();
    for folder in [".deps", "deps", ".lib"] {
        let candidate = host.docroot.join(folder);
        if candidate.is_dir() {
            pythonpath_parts.push(candidate);
        }
    }

    let (inline_envs, _) = extract_inline_envs_and_tokens(&host.python.entry);
    for (k, v) in inline_envs
        .into_iter()
        .chain(parse_env_lines(&host.python.env_vars))
    {
        if k.eq_ignore_ascii_case("PYTHONPATH") {
            for seg in v.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                let p = PathBuf::from(seg);
                let resolved = if p.is_absolute() {
                    p
                } else {
                    host.docroot.join(p)
                };
                if !pythonpath_parts.contains(&resolved) {
                    pythonpath_parts.push(resolved);
                }
            }
        } else {
            cmd.env(k, v);
        }
    }

    if !pythonpath_parts.is_empty() {
        if let Some(existing_pp) = std::env::var_os("PYTHONPATH") {
            for p in std::env::split_paths(&existing_pp) {
                if !p.as_os_str().is_empty() && !pythonpath_parts.contains(&p) {
                    pythonpath_parts.push(p);
                }
            }
        }
        if let Ok(joined) = std::env::join_paths(&pythonpath_parts) {
            cmd.env("PYTHONPATH", joined);
        }
    }

    cmd.spawn()
        .with_context(|| format!("spawning {} {}", python_exe.display(), args.join(" ")))
}

/// Parses `KEY=VALUE` lines as well as PowerShell `$env:KEY = 'VALUE'` lines.
pub fn parse_env_lines(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(rest) = t.strip_prefix("$env:").or_else(|| t.strip_prefix("$ENV:")) {
            t = rest.trim();
        } else if let Some(rest) = t.strip_prefix("set ").or_else(|| t.strip_prefix("SET ")) {
            t = rest.trim();
        }
        if let Some((k, v)) = t.split_once('=') {
            let k = k.trim();
            let v = v.trim().trim_matches('"').trim_matches('\'');
            if !k.is_empty() {
                out.push((k.to_string(), v.to_string()));
            }
        }
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_powershell_and_dotenv_lines() {
        let parsed = parse_env_lines(
            "# comment\n$env:PYTHONPATH = '.deps'\nFLASK_DEBUG=1\nset APP_ENV=\"prod\"\n",
        );
        assert_eq!(
            parsed,
            vec![
                ("PYTHONPATH".into(), ".deps".into()),
                ("FLASK_DEBUG".into(), "1".into()),
                ("APP_ENV".into(), "prod".into()),
            ]
        );
    }

    #[test]
    fn normalizes_pasted_flask_command_and_detects_flask() {
        let mut h = Host::default();
        h.python.preset = PythonPreset::Custom;
        h.python.entry = "python -m flask --app app.py run".into();
        let args = build_args(&h, 5105);
        assert_eq!(
            args,
            vec![
                "-m",
                "flask",
                "--app",
                "app.py",
                "run",
                "--host",
                "127.0.0.1",
                "--port",
                "5105",
                "--no-reload"
            ]
        );

        let tmp = std::env::temp_dir().join("nivora_flask_detect_test");
        let _ = std::fs::create_dir_all(&tmp);
        std::fs::write(
            tmp.join("app.py"),
            "from flask import Flask\napp = Flask(__name__)\nif __name__ == '__main__':\n    app.run()\n",
        )
        .unwrap();
        let detected = auto_detect_args(&tmp, "", 5107);
        assert_eq!(
            detected,
            vec![
                "-m", "flask", "--app", "app.py", "run", "--host", "127.0.0.1", "--port", "5107"
            ]
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn supports_script_preset_and_activate_chain() {
        let mut h = Host::default();
        h.python.preset = PythonPreset::Custom;
        h.python.entry = r".venv\Scripts\activate && python run.py".into();
        assert_eq!(build_args(&h, 5109), vec!["run.py"]);

        let tmp = std::env::temp_dir().join("nivora_run_py_test");
        let _ = std::fs::create_dir_all(&tmp);
        std::fs::write(tmp.join("run.py"), "print('ok')\n").unwrap();
        let mut h2 = Host::default();
        h2.docroot = tmp.clone();
        h2.python.preset = PythonPreset::Script;
        assert_eq!(build_args(&h2, 5110), vec!["run.py"]);

        h2.python.preset = PythonPreset::Auto;
        assert_eq!(build_args(&h2, 5111), vec!["run.py"]);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn extracts_inline_powershell_env_and_flask_preset_command() {
        let mut h = Host::default();
        h.python.preset = PythonPreset::Custom;
        h.python.entry = "$env:PYTHONPATH = '.deps' python -m flask --app app.py run".into();
        let (envs, _) = extract_inline_envs_and_tokens(&h.python.entry);
        assert_eq!(envs, vec![("PYTHONPATH".into(), ".deps".into())]);
        assert_eq!(
            build_args(&h, 5000),
            vec!["-m", "flask", "--app", "app.py", "run", "--host", "127.0.0.1", "--port", "5000", "--no-reload"]
        );

        let mut hf = Host::default();
        hf.python.preset = PythonPreset::Flask;
        hf.python.entry = "python -m flask --app app.py run".into();
        assert_eq!(
            build_args(&hf, 5001),
            vec!["-m", "flask", "--app", "app.py", "run", "--host", "127.0.0.1", "--port", "5001", "--no-reload"]
        );
    }
}
