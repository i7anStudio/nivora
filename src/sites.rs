//! Helpers for website folders.

use std::path::Path;

/// Create a document root with a small starter `index.php`.
pub fn create_site_folder(dir: &Path, host: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let index_php = dir.join("index.php");
    let index_html = dir.join("index.html");
    if !index_php.exists() && !index_html.exists() {
        std::fs::write(index_php, starter_page(host))?;
    }
    Ok(())
}

fn starter_page(host: &str) -> String {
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
