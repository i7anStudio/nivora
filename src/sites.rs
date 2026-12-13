//! Helpers for PHP and Python website folders.

use std::path::Path;

/// Create a PHP/static document root with a small starter `index.php`.
pub fn create_site_folder(dir: &Path, host: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let index_php = dir.join("index.php");
    let index_html = dir.join("index.html");
    if !index_php.exists() && !index_html.exists() {
        std::fs::write(index_php, starter_php_page(host))?;
    }
    Ok(())
}

/// Create a Python web project folder with a zero-dependency starter `app.py`
/// (only if no `app.py`, `main.py`, or `manage.py` exists yet).
pub fn create_python_site_folder(dir: &Path, host: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let has_entry = ["app.py", "run.py", "main.py", "manage.py", "server.py", "wsgi.py", "asgi.py"]
        .iter()
        .any(|f| dir.join(f).exists());
    if !has_entry {
        std::fs::write(dir.join("app.py"), starter_python_app(host))?;
    }
    Ok(())
}

fn starter_php_page(host: &str) -> String {
    let host = host.replace(['<', '>', '"', '\''], "");
    format!(
        r#"<?php
// Starter page created by Nivora - replace it with your own project.
if (isset($_GET['phpinfo'])) {{ phpinfo(); exit; }}
$https = (!empty($_SERVER['HTTPS']) && $_SERVER['HTTPS'] !== 'off');
$exts = ['mysqli', 'pdo_mysql', 'openssl', 'curl', 'mbstring', 'gd', 'intl', 'zip'];
?><!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{host} - Nivora</title>
<style>
  body {{ font-family: system-ui, "Segoe UI", Tahoma, sans-serif; background: #0f172a; color: #e2e8f0; margin: 0; }}
  main {{ max-width: 760px; margin: 8vh auto; padding: 32px; background: #1e293b; border-radius: 16px; }}
  h1 {{ margin-top: 0; color: #38bdf8; }}
  code {{ background: #0f172a; padding: 2px 6px; border-radius: 6px; }}
  .ok {{ color: #4ade80; }} .no {{ color: #f87171; }}
  a {{ color: #38bdf8; }}
  li {{ margin: 4px 0; }}
</style>
</head>
<body>
<main>
  <h1>&#9889; {host} is working!</h1>
  <p>This site is served by <strong>Nivora</strong>.
     Put your project files in:<br><code><?= htmlspecialchars(__DIR__) ?></code></p>
  <ul>
    <li>PHP version: <strong><?= PHP_VERSION ?></strong></li>
    <li>Server: <?= htmlspecialchars($_SERVER['SERVER_SOFTWARE'] ?? 'Apache') ?></li>
    <li>Connection: <?= $https ? '<span class="ok">HTTPS &#128274;</span>' : 'HTTP' ?></li>
    <li>Extensions:
      <?php foreach ($exts as $e): ?>
        <span class="<?= extension_loaded($e) ? 'ok' : 'no' ?>"><?= $e ?></span>
      <?php endforeach; ?>
    </li>
  </ul>
  <p><a href="?phpinfo=1">Show phpinfo()</a> &nbsp;&middot;&nbsp; <a href="/phpmyadmin/">Open phpMyAdmin (/phpmyadmin)</a></p>
  <p>MySQL: host <code>127.0.0.1</code>, user <code>root</code>, password as set in Nivora &rarr; Settings.</p>
  <p style="margin-top:24px;font-size:12px;opacity:.65">Powered by <a href="https://github.com/i7anStudio/nivora">Nivora</a> &mdash; Created by <a href="https://github.com/i7anStudio">i7anStudio</a></p>
</main>
</body>
</html>
"#
    )
}

fn starter_python_app(host: &str) -> String {
    let host = host.replace(['<', '>', '"', '\''], "");
    format!(
        r#"# Starter Python web app created by Nivora — replace with Flask, FastAPI, Django, or your own code!
# Nivora automatically sets PORT and HOST=127.0.0.1 and proxies HTTP/HTTPS requests from Apache.

import html
import json
import os
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HOST = os.environ.get("HOST", "127.0.0.1")
PORT = int(os.environ.get("PORT", "5100"))


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        proto = self.headers.get("X-Forwarded-Proto", "http")
        req_host = self.headers.get("Host", "{host}")
        if self.path.startswith("/api/json") or self.path.endswith(".json"):
            payload = {{
                "ok": True,
                "host": req_host,
                "path": self.path,
                "scheme": proto,
                "python": sys.version.split()[0],
            }}
            body = json.dumps(payload, ensure_ascii=False, indent=2).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return

        safe_path = html.escape(self.path)
        safe_host = html.escape(req_host)
        safe_dir = html.escape(os.path.dirname(os.path.abspath(__file__)))
        badge = '<span class="ok">HTTPS &#128274;</span>' if proto == "https" else "HTTP"
        page = f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{{safe_host}} (Python) - Nivora</title>
<style>
  body {{{{ font-family: system-ui, "Segoe UI", Tahoma, sans-serif; background: #0f172a; color: #e2e8f0; margin: 0; }}}}
  main {{{{ max-width: 780px; margin: 7vh auto; padding: 32px; background: #1e293b; border-radius: 16px; }}}}
  h1 {{{{ margin-top: 0; color: #facc15; }}}}
  code, pre {{{{ background: #0f172a; padding: 3px 8px; border-radius: 6px; }}}}
  .ok {{{{ color: #4ade80; }}}}
  a {{{{ color: #38bdf8; }}}}
  li {{{{ margin: 6px 0; }}}}
</style>
</head>
<body>
<main>
  <h1>&#128013; Python Web Project is running!</h1>
  <p>Managed directly by <strong>Nivora</strong> (no external terminal required).<br>
     Project folder: <code>{{safe_dir}}</code></p>
  <ul>
    <li>Domain / Link: <strong>{{safe_host}}</strong></li>
    <li>Current Route Path: <code>{{safe_path}}</code> &nbsp;(try <a href="/hello-world">/hello-world</a> or <a href="/api/json">/api/json</a>)</li>
    <li>Python Version: <strong>{{html.escape(sys.version.split()[0])}}</strong></li>
    <li>Connection: {{badge}} (proxied via Apache &rarr; <code>127.0.0.1:{{PORT}}</code>)</li>
  </ul>
  <p>Replace <code>app.py</code> with <strong>FastAPI</strong>, <strong>Flask</strong>, or <strong>Django</strong> — Nivora detects them automatically!</p>
  <p style="margin-top:24px;font-size:12px;opacity:.65">Powered by <a href="https://github.com/i7anStudio/nivora">Nivora</a> &mdash; Created by <a href="https://github.com/i7anStudio">i7anStudio</a></p>
</main>
</body>
</html>""".encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(page)))
        self.end_headers()
        self.wfile.write(page)


if __name__ == "__main__":
    print(f"Starting Nivora Python app for {host} on http://{{HOST}}:{{PORT}} ...", flush=True)
    ThreadingHTTPServer((HOST, PORT), Handler).serve_forever()
"#
    )
}
