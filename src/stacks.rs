//! Discovery and ZIP import of server versions ("stacks").
//!
//! Any folder below a stack root that looks like Apache (`bin/httpd.exe`),
//! PHP (`php-cgi.exe`) or MySQL (`bin/mysqld.exe`) is detected automatically and its
//! version is read from the binary itself. Users can also import an official `.zip`
//! archive directly from the UI when updating Apache, PHP or MySQL.

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::paths;
use crate::process::{hidden, run_capture};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Serialize, Deserialize)]
pub enum Kind {
    Apache,
    Php,
    Mysql,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Apache => "Apache",
            Kind::Php => "PHP",
            Kind::Mysql => "MySQL",
        }
    }
    pub fn folder(self) -> &'static str {
        match self {
            Kind::Apache => "apache",
            Kind::Php => "php",
            Kind::Mysql => "mysql",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stack {
    pub kind: Kind,
    /// Version string, also used as the unique key ("8.6.0").
    pub version: String,
    pub path: PathBuf,
}

impl Stack {
    pub fn httpd(&self) -> PathBuf {
        self.path.join("bin").join("httpd.exe")
    }
    pub fn php_cgi(&self) -> PathBuf {
        self.path.join("php-cgi.exe")
    }
    pub fn php_cli(&self) -> PathBuf {
        self.path.join("php.exe")
    }
    pub fn mysqld(&self) -> PathBuf {
        self.path.join("bin").join("mysqld.exe")
    }
    pub fn mysqladmin(&self) -> PathBuf {
        self.path.join("bin").join("mysqladmin.exe")
    }
    pub fn mysql_client(&self) -> PathBuf {
        self.path.join("bin").join("mysql.exe")
    }
    pub fn has_module(&self, file: &str) -> bool {
        self.path.join("modules").join(file).exists()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Inventory {
    pub apache: Vec<Stack>,
    pub php: Vec<Stack>,
    pub mysql: Vec<Stack>,
}

impl Inventory {
    pub fn list(&self, kind: Kind) -> &[Stack] {
        match kind {
            Kind::Apache => &self.apache,
            Kind::Php => &self.php,
            Kind::Mysql => &self.mysql,
        }
    }

    pub fn find(&self, kind: Kind, version: &str) -> Option<&Stack> {
        self.list(kind).iter().find(|s| s.version == version)
    }

    /// The requested version, or the newest one installed.
    pub fn pick(&self, kind: Kind, version: &str) -> Option<&Stack> {
        self.find(kind, version).or_else(|| self.list(kind).first())
    }

    pub fn index_of(&self, kind: Kind, version: &str) -> Option<usize> {
        self.list(kind).iter().position(|s| s.version == version)
    }

    pub fn is_empty(&self) -> bool {
        self.apache.is_empty() && self.php.is_empty() && self.mysql.is_empty()
    }
}

pub fn detect_kind(dir: &Path) -> Option<Kind> {
    if dir.join("bin").join("httpd.exe").is_file() {
        Some(Kind::Apache)
    } else if dir.join("php-cgi.exe").is_file() {
        Some(Kind::Php)
    } else if dir.join("bin").join("mysqld.exe").is_file() {
        Some(Kind::Mysql)
    } else {
        None
    }
}

/// Scan all stack roots plus the user-registered extra folders.
pub fn scan(extra: &[PathBuf]) -> Inventory {
    let mut roots = paths::stack_search_roots();
    roots.extend(extra.iter().cloned());

    let mut found: Vec<Stack> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for root in roots {
        walk(&root, 0, &mut found, &mut seen);
    }

    let mut inv = Inventory::default();
    for s in found {
        match s.kind {
            Kind::Apache => inv.apache.push(s),
            Kind::Php => inv.php.push(s),
            Kind::Mysql => inv.mysql.push(s),
        }
    }
    for list in [&mut inv.apache, &mut inv.php, &mut inv.mysql] {
        list.sort_by(|a, b| version_key(&b.version).cmp(&version_key(&a.version)));
        // keep version strings unique, they are used as keys
        let mut used = std::collections::HashMap::<String, usize>::new();
        for s in list.iter_mut() {
            let n = used.entry(s.version.clone()).or_insert(0);
            *n += 1;
            if *n > 1 {
                s.version = format!("{}-{}", s.version, n);
            }
        }
    }
    inv
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<Stack>, seen: &mut std::collections::HashSet<String>) {
    if !dir.is_dir() {
        return;
    }
    if let Some(kind) = detect_kind(dir) {
        if seen.insert(paths::canon(dir)) {
            let version = probe_version(kind, dir).unwrap_or_else(|| {
                dir.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "unknown".into())
            });
            out.push(Stack {
                kind,
                version,
                path: dir.to_path_buf(),
            });
        }
        return;
    }
    if depth >= 3 {
        return;
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        let mut subs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        subs.sort();
        for p in subs {
            walk(&p, depth + 1, out, seen);
        }
    }
}

fn probe_version(kind: Kind, dir: &Path) -> Option<String> {
    let (exe, args): (PathBuf, &[&str]) = match kind {
        Kind::Apache => (dir.join("bin").join("httpd.exe"), &["-v"]),
        Kind::Php => {
            let cli = dir.join("php.exe");
            if cli.exists() {
                (cli, &["-n", "-v"])
            } else {
                (dir.join("php-cgi.exe"), &["-n", "-v"])
            }
        }
        Kind::Mysql => (dir.join("bin").join("mysqld.exe"), &["--version"]),
    };
    let (_, out) = run_capture(hidden(&exe).args(args).current_dir(dir)).ok()?;
    parse_version(kind, &out)
}

pub fn parse_version(kind: Kind, out: &str) -> Option<String> {
    let token = match kind {
        Kind::Apache => out.split("Apache/").nth(1)?.split_whitespace().next()?,
        Kind::Php => {
            let line = out.lines().find(|l| l.trim_start().starts_with("PHP "))?;
            line.split_whitespace().nth(1)?
        }
        Kind::Mysql => {
            let mut it = out.split_whitespace();
            it.position(|w| w == "Ver")?;
            it.next()?
        }
    };
    let v: String = token
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .collect();
    (!v.is_empty()).then_some(v)
}

/// Numeric sort key: "8.10.2" > "8.9.12".
pub fn version_key(v: &str) -> Vec<u64> {
    v.split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap_or(0))
        .collect()
}

/// Import an official Apache / PHP / MySQL `.zip` archive into `primary_stacks_dir()`.
pub fn import_zip(zip_path: &Path) -> anyhow::Result<Stack> {
    let stage = paths::tmp_dir().join(format!(
        "import_{}",
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    std::fs::create_dir_all(&stage)?;

    let (ok, out) = run_capture(hidden("tar.exe").arg("-xf").arg(zip_path).arg("-C").arg(&stage))?;
    if !ok {
        let _ = std::fs::remove_dir_all(&stage);
        anyhow::bail!("Failed to extract archive:\n{}", out.trim());
    }

    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    walk(&stage, 0, &mut found, &mut seen);

    let Some(detected) = found.into_iter().next() else {
        let _ = std::fs::remove_dir_all(&stage);
        anyhow::bail!(
            "No Apache (bin/httpd.exe), PHP (php-cgi.exe) or MySQL (bin/mysqld.exe) found inside {}",
            zip_path.display()
        );
    };

    let dest_parent = paths::primary_stacks_dir().join(detected.kind.folder());
    std::fs::create_dir_all(&dest_parent)?;
    let base_name = format!("{}-{}", detected.kind.folder(), detected.version);
    let mut dest = dest_parent.join(&base_name);
    let mut suffix = 2usize;
    while dest.exists() {
        dest = dest_parent.join(format!("{base_name}-{suffix}"));
        suffix += 1;
    }

    move_dir(&detected.path, &dest)
        .with_context(|| format!("moving extracted stack to {}", dest.display()))?;
    let _ = std::fs::remove_dir_all(&stage);

    Ok(Stack {
        kind: detected.kind,
        version: detected.version,
        path: dest,
    })
}

fn move_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    if std::fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    copy_dir_recursive(src, dst)?;
    let _ = std::fs::remove_dir_all(src);
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions() {
        assert_eq!(
            parse_version(
                Kind::Apache,
                "Server version: Apache/2.4.71 (Win64)\nApache Lounge"
            )
            .as_deref(),
            Some("2.4.71")
        );
        assert_eq!(
            parse_version(Kind::Php, "PHP 8.6.0 (cli) (built: Nov 18 2026)").as_deref(),
            Some("8.6.0")
        );
        assert_eq!(
            parse_version(
                Kind::Mysql,
                "D:\\mysql\\bin\\mysqld.exe  Ver 26.10.0 for Win64 on x86_64"
            )
            .as_deref(),
            Some("26.10.0")
        );
        assert!(version_key("8.10.0") > version_key("8.9.9"));
    }
}
