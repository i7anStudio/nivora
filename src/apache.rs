//! Generates a complete httpd.conf for the selected Apache version.
//! Supports PHP FastCGI worker pools, Python HTTP/WebSocket reverse proxy (full domain
//! or sub-path like `myproject.test/xxxxx`), HTTPS SNI certificates, phpMyAdmin,
//! host-preserving HTTP->HTTPS redirects, Nivora LAN Portal, and per-host dedicated LAN ports.

use std::collections::HashMap;
use std::fmt::Write;
use std::path::PathBuf;

use crate::config::{Host, Settings, LAN_PORTAL_HOST};
use crate::netinfo;
use crate::paths::{self, slash};
use crate::python;
use crate::stacks::Stack;

/// A running group of php-cgi workers for one PHP version.
#[derive(Clone, Debug)]
pub struct PoolPlan {
    pub version: String,
    pub name: String,
    pub ports: Vec<u16>,
}

const MODULES: &[(&str, &str)] = &[
    ("access_compat_module", "mod_access_compat.so"),
    ("actions_module", "mod_actions.so"),
    ("alias_module", "mod_alias.so"),
    ("allowmethods_module", "mod_allowmethods.so"),
    ("auth_basic_module", "mod_auth_basic.so"),
    ("authn_core_module", "mod_authn_core.so"),
    ("authn_file_module", "mod_authn_file.so"),
    ("authz_core_module", "mod_authz_core.so"),
    ("authz_groupfile_module", "mod_authz_groupfile.so"),
    ("authz_host_module", "mod_authz_host.so"),
    ("authz_user_module", "mod_authz_user.so"),
    ("autoindex_module", "mod_autoindex.so"),
    ("dir_module", "mod_dir.so"),
    ("env_module", "mod_env.so"),
    ("expires_module", "mod_expires.so"),
    ("filter_module", "mod_filter.so"),
    ("deflate_module", "mod_deflate.so"),
    ("headers_module", "mod_headers.so"),
    ("include_module", "mod_include.so"),
    ("log_config_module", "mod_log_config.so"),
    ("mime_module", "mod_mime.so"),
    ("negotiation_module", "mod_negotiation.so"),
    ("rewrite_module", "mod_rewrite.so"),
    ("setenvif_module", "mod_setenvif.so"),
    ("socache_shmcb_module", "mod_socache_shmcb.so"),
    ("ssl_module", "mod_ssl.so"),
    ("proxy_module", "mod_proxy.so"),
    ("proxy_fcgi_module", "mod_proxy_fcgi.so"),
    ("proxy_http_module", "mod_proxy_http.so"),
    ("proxy_wstunnel_module", "mod_proxy_wstunnel.so"),
    ("slotmem_shm_module", "mod_slotmem_shm.so"),
    ("proxy_balancer_module", "mod_proxy_balancer.so"),
    ("lbmethod_byrequests_module", "mod_lbmethod_byrequests.so"),
];

const REQUIRED: &[&str] = &[
    "mod_proxy.so",
    "mod_proxy_fcgi.so",
    "mod_proxy_http.so",
    "mod_proxy_balancer.so",
    "mod_slotmem_shm.so",
    "mod_lbmethod_byrequests.so",
    "mod_dir.so",
    "mod_mime.so",
    "mod_authz_core.so",
    "mod_log_config.so",
];

/// Plain-HTTP-on-HTTPS-port helper so typing `192.168.1.50:8441` without `https://`
/// automatically upgrades in the browser instead of showing an ugly 400 error.
const HTTPS_PORT_400_DOC: &str = "\"<!doctype html><html><head><meta charset='utf-8'><script>if(location.protocol==='http:')location.replace('https://'+location.host+location.pathname+location.search);</script></head><body>Redirecting to HTTPS...</body></html>\"";

pub fn conf_path(apache: &Stack) -> PathBuf {
    paths::conf_dir()
        .join("apache")
        .join(&apache.version)
        .join("httpd.conf")
}

pub fn custom_conf_path() -> PathBuf {
    paths::conf_dir().join("apache").join("custom.conf")
}

pub fn error_log() -> PathBuf {
    paths::logs_dir().join("apache_error.log")
}
pub fn access_log() -> PathBuf {
    paths::logs_dir().join("apache_access.log")
}

pub fn check_modules(apache: &Stack) -> anyhow::Result<()> {
    let missing: Vec<&str> = REQUIRED
        .iter()
        .copied()
        .filter(|m| !apache.has_module(m))
        .collect();
    if !missing.is_empty() {
        anyhow::bail!(
            "Apache {} is missing required modules: {}",
            apache.version,
            missing.join(", ")
        );
    }
    Ok(())
}

/// Build httpd.conf.
/// * `php_for_host` maps host name -> PHP pool name.
/// * `python_ports` maps host name -> internal Python loopback port.
/// * `lan_ports` maps host name -> dedicated external LAN port (`https://<LAN-IP>:<port>/`).
/// * `lan_ips` lists active LAN IPv4 addresses for `sslip.io` / `nip.io` wildcard aliases.
#[allow(clippy::too_many_arguments)]
pub fn generate(
    settings: &Settings,
    apache: &Stack,
    pools: &[PoolPlan],
    php_for_host: &HashMap<String, String>,
    python_ports: &HashMap<String, u16>,
    certs: &HashMap<String, (PathBuf, PathBuf)>,
    pma: Option<(&std::path::Path, &str)>,
    lan_ips: &[String],
    lan_ports: &HashMap<String, u16>,
) -> String {
    let mut c = String::new();
    let ip = if settings.listen_lan {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    };
    let use_ssl = !certs.is_empty() && apache.has_module("mod_ssl.so");
    let has_headers = apache.has_module("mod_headers.so");
    let has_rewrite = apache.has_module("mod_rewrite.so");
    let portal_dir = paths::portal_dir();
    let portal_slash = slash(&portal_dir);

    let default_root = settings
        .hosts
        .iter()
        .find(|h| h.name == "localhost")
        .map(|h| h.docroot.clone())
        .unwrap_or_else(|| settings.sites_root.clone());

    let _ = writeln!(
        c,
        "# Generated by Nivora for Apache {} - do not edit, changes are overwritten.",
        apache.version
    );
    let _ = writeln!(
        c,
        "# Put your own directives into: {}\n",
        slash(&custom_conf_path())
    );
    let _ = writeln!(c, "Define NIVORA_DATA \"{}\"", slash(paths::data_dir()));
    let _ = writeln!(c, "ServerRoot \"{}\"", slash(&apache.path));
    let _ = writeln!(c, "Listen {ip}:{}", settings.http_port);
    if use_ssl {
        let _ = writeln!(c, "Listen {ip}:{}", settings.https_port);
    }

    // Dedicated LAN ports so every site can be opened directly via `<LAN-IP>:<port>` without DNS!
    let mut extra_ports: Vec<u16> = lan_ports.values().copied().collect();
    extra_ports.sort_unstable();
    extra_ports.dedup();
    for p in &extra_ports {
        if *p != settings.http_port && (!use_ssl || *p != settings.https_port) {
            let _ = writeln!(c, "Listen {ip}:{p}");
        }
    }

    c.push('\n');
    for (name, file) in MODULES {
        if *file == "mod_ssl.so" && !use_ssl {
            continue;
        }
        if apache.has_module(file) {
            let _ = writeln!(c, "LoadModule {name} modules/{file}");
        }
    }
    let _ = writeln!(
        c,
        r#"
ServerName localhost:{http}
ServerAdmin admin@localhost
ServerTokens Prod
ServerSignature Off
DocumentRoot "{root}"

<Directory />
    AllowOverride None
    Require all denied
</Directory>

DirectoryIndex index.php index.html index.htm
<Files ".ht*">
    Require all denied
</Files>

ErrorLog "{err}"
LogLevel warn
LogFormat "%h %l %u %t \"%r\" %>s %b \"%{{Referer}}i\" \"%{{User-Agent}}i\" %{{Host}}i" combined
CustomLog "{acc}" combined
PidFile "{pid}"

TypesConfig conf/mime.types
AddType application/x-compress .Z
AddType application/x-gzip .gz .tgz
AddType application/wasm .wasm
AddType application/x-x509-ca-cert .crt
AddType text/plain .ps1
AddDefaultCharset UTF-8

Timeout 300
KeepAlive On
EnableMMAP off
EnableSendfile off
AcceptFilter http none
AcceptFilter https none
ThreadsPerChild 150
ProxyTimeout 300
ProxyFCGIBackendType GENERIC
ProxyFCGISetEnvIf "reqenv('SCRIPT_FILENAME') =~ m#([A-Za-z]:/.*)$#" SCRIPT_FILENAME "$1"
"#,
        http = settings.http_port,
        root = slash(&default_root),
        err = slash(&error_log()),
        acc = slash(&access_log()),
        pid = slash(&paths::run_dir().join("httpd.pid")),
    );

    if use_ssl {
        let _ = writeln!(
            c,
            r#"SSLSessionCache "shmcb:{}(512000)"
SSLSessionCacheTimeout 300
SSLProtocol all -SSLv3 -TLSv1 -TLSv1.1
SSLHonorCipherOrder off
"#,
            slash(&paths::run_dir().join("ssl_scache"))
        );
    }

    // PHP FastCGI pools:
    // `disablereuse=On` prevents single-connection Windows `php-cgi.exe` deadlocks.
    for p in pools {
        let _ = writeln!(c, "# PHP {}", p.version);
        let _ = writeln!(c, "<Proxy \"balancer://{}\">", p.name);
        for port in &p.ports {
            let _ = writeln!(
                c,
                "    BalancerMember \"fcgi://127.0.0.1:{port}\" disablereuse=On retry=0 connectiontimeout=10 timeout=300"
            );
        }
        let _ = writeln!(c, "</Proxy>\n");
    }

    // Built-in Nivora LAN Portal & 1-click Root CA / Client Setup endpoints (available on EVERY VirtualHost)
    let _ = writeln!(
        c,
        r#"# Nivora LAN Portal & HTTPS Root CA bootstrap
Alias /nivora-ca.crt "{portal_slash}/nivora-root-ca.crt"
Alias /__nivora__ "{portal_slash}"
<Directory "{portal_slash}">
    Options FollowSymLinks
    AllowOverride None
    Require all granted
    DirectoryIndex index.html
</Directory>
"#
    );

    // Global /phpmyadmin alias (works on localhost and any VirtualHost)
    if let Some((pma_dir, pma_pool)) = pma {
        let pma_slash = slash(pma_dir);
        let _ = writeln!(
            c,
            r#"# phpMyAdmin
Alias /phpmyadmin "{pma_slash}"
Alias /phpMyAdmin "{pma_slash}"
<Directory "{pma_slash}">
    Options Indexes FollowSymLinks
    AllowOverride All
    Require all granted
    DirectoryIndex index.php
    <FilesMatch "\.php$">
        <If "-f %{{REQUEST_FILENAME}}">
            SetHandler "proxy:balancer://{pma_pool}/"
        </If>
    </FilesMatch>
</Directory>
"#
        );
    }

    // When `listen_lan` is ON and `lan_default_host == "__portal__"` (or doesn't match a specific host),
    // place the Nivora LAN Portal VirtualHost FIRST so `http://<LAN-IP>/` and `https://<LAN-IP>/`
    // show the directory of ALL sites + 1-click HTTPS/client setup instead of getting stuck on 1 site!
    let portal_is_default = settings.listen_lan
        && (settings.lan_default_host == LAN_PORTAL_HOST
            || settings.lan_default_host.is_empty()
            || !settings
                .enabled_hosts()
                .any(|h| h.name == settings.lan_default_host));

    if portal_is_default {
        write_portal_vhost(&mut c, settings.http_port, &portal_slash, lan_ips, None);
        if use_ssl {
            if let Some(pair) = certs.get(LAN_PORTAL_HOST) {
                write_portal_vhost(
                    &mut c,
                    settings.https_port,
                    &portal_slash,
                    lan_ips,
                    Some(pair),
                );
            }
        }
    }

    // Virtual hosts ordering:
    let lan_def = if settings.listen_lan && !portal_is_default {
        settings.lan_default_host.as_str()
    } else {
        "localhost"
    };
    let mut hosts: Vec<&Host> = settings.enabled_hosts().collect();
    hosts.sort_by_key(|h| {
        if h.name == lan_def {
            0
        } else if h.name == "localhost" {
            1
        } else {
            2
        }
    });

    for h in &hosts {
        let pool = php_for_host.get(&h.name);
        let py_port = if h.is_python() {
            python_ports.get(&h.name).copied()
        } else {
            None
        };

        let mut extra_aliases = settings
            .effective_host_names(h)
            .into_iter()
            .filter(|n| !n.eq_ignore_ascii_case(&h.name))
            .collect::<Vec<_>>();
        if settings.listen_lan {
            for wa in netinfo::lan_wildcard_aliases(&h.name, lan_ips) {
                if !extra_aliases.contains(&wa) {
                    extra_aliases.push(wa);
                }
            }
        }
        let mut http_aliases = extra_aliases.clone();
        if h.name == "localhost" && !http_aliases.iter().any(|a| a == "127.0.0.1") {
            http_aliases.push("127.0.0.1".into());
        }
        // RFC 6066 §3 forbids IP literals in TLS SNI, so Apache 2.4.64+ always completes
        // IP-based TLS handshakes on the FIRST SSL VirtualHost and returns `421 Misdirected Request`
        // if a non-first SSL VirtualHost claims an IP literal in `ServerAlias`.
        let ssl_aliases: Vec<String> = extra_aliases
            .iter()
            .filter(|a| a.parse::<std::net::IpAddr>().is_err())
            .cloned()
            .collect();

        let has_ssl_cert = use_ssl && certs.contains_key(&h.name);
        let redirect_https = has_ssl_cert && h.force_https;
        write_vhost(
            &mut c,
            h,
            settings.http_port,
            settings.https_port,
            pool,
            py_port,
            None,
            redirect_https,
            has_headers,
            has_rewrite,
            &http_aliases,
        );
        if has_ssl_cert {
            if let Some(pair) = certs.get(&h.name) {
                write_vhost(
                    &mut c,
                    h,
                    settings.https_port,
                    settings.https_port,
                    pool,
                    py_port,
                    Some(pair),
                    false,
                    has_headers,
                    has_rewrite,
                    &ssl_aliases,
                );
            }
        }

        // Dedicated LAN IP port VirtualHost (`https://192.168.1.50:8441/`, `:8442/`, ...)
        if let Some(&ded_port) = lan_ports.get(&h.name) {
            if ded_port != settings.http_port && (!use_ssl || ded_port != settings.https_port) {
                let ssl_pair = if has_ssl_cert {
                    certs.get(&h.name)
                } else {
                    None
                };
                write_vhost(
                    &mut c,
                    h,
                    ded_port,
                    ded_port,
                    pool,
                    py_port,
                    ssl_pair,
                    false,
                    has_headers,
                    has_rewrite,
                    &extra_aliases,
                );
            }
        }
    }

    let custom = custom_conf_path();
    let _ = writeln!(c, "IncludeOptional \"{}\"", slash(&custom));
    c
}

fn write_portal_vhost(
    c: &mut String,
    port: u16,
    portal_slash: &str,
    lan_ips: &[String],
    ssl: Option<&(PathBuf, PathBuf)>,
) {
    let _ = writeln!(c, "# Nivora LAN Portal (default catch-all for direct LAN IP access)");
    let _ = writeln!(c, "<VirtualHost *:{port}>");
    let _ = writeln!(c, "    ServerName nivora.lan");
    if !lan_ips.is_empty() {
        let _ = writeln!(c, "    ServerAlias {}", lan_ips.join(" "));
    }
    let _ = writeln!(c, "    DocumentRoot \"{portal_slash}\"");
    let _ = writeln!(
        c,
        "    <Directory \"{portal_slash}\">\n        Options FollowSymLinks\n        AllowOverride None\n        Require all granted\n        DirectoryIndex index.html\n    </Directory>"
    );
    if let Some((crt, key)) = ssl {
        let _ = writeln!(c, "    SSLEngine on");
        let _ = writeln!(c, "    SSLCertificateFile \"{}\"", slash(crt));
        let _ = writeln!(c, "    SSLCertificateKeyFile \"{}\"", slash(key));
        let _ = writeln!(c, "    ErrorDocument 400 {HTTPS_PORT_400_DOC}");
    }
    let _ = writeln!(c, "</VirtualHost>\n");
}

#[allow(clippy::too_many_arguments)]
fn write_vhost(
    c: &mut String,
    h: &Host,
    port: u16,
    https_port: u16,
    pool: Option<&String>,
    py_port: Option<u16>,
    ssl: Option<&(PathBuf, PathBuf)>,
    redirect_to_https: bool,
    has_headers: bool,
    has_rewrite: bool,
    extra_aliases: &[String],
) {
    let root = slash(&h.docroot);
    let _ = writeln!(c, "<VirtualHost *:{port}>");
    let _ = writeln!(c, "    ServerName {}", h.name);

    let mut aliases: Vec<&str> = h
        .aliases
        .iter()
        .filter(|a| !a.is_empty())
        .map(String::as_str)
        .collect();
    for ea in extra_aliases {
        if !ea.eq_ignore_ascii_case(&h.name) && !aliases.iter().any(|x| x.eq_ignore_ascii_case(ea)) {
            aliases.push(ea.as_str());
        }
    }
    if !aliases.is_empty() {
        let _ = writeln!(c, "    ServerAlias {}", aliases.join(" "));
    }

    if redirect_to_https {
        // Preserve the incoming hostname OR LAN IP (`%{HTTP_HOST}` stripped of `:port`)
        // so `http://192.168.1.50/` redirects to `https://192.168.1.50/` instead of breaking
        // on an unresolvable `.test` domain, while keeping `/__nivora__/` & `/nivora-ca.crt`
        // accessible over plain HTTP for 1-click Root CA bootstrapping!
        let port_part = if https_port == 443 {
            String::new()
        } else {
            format!(":{https_port}")
        };
        if has_rewrite {
            let _ = writeln!(c, "    RewriteEngine On");
            let _ = writeln!(
                c,
                "    RewriteCond %{{REQUEST_URI}} !^/(__nivora__|nivora-ca\\.crt)"
            );
            let _ = writeln!(c, "    RewriteCond %{{HTTP_HOST}} ^([^:]+)");
            let _ = writeln!(
                c,
                "    RewriteRule ^ https://%1{port_part}%{{REQUEST_URI}} [R=302,L]"
            );
            let _ = writeln!(
                c,
                "    RewriteCond %{{REQUEST_URI}} !^/(__nivora__|nivora-ca\\.crt)"
            );
            let _ = writeln!(c, "    RewriteCond %{{HTTP_HOST}} ^$");
            let _ = writeln!(
                c,
                "    RewriteRule ^ https://{}{port_part}%{{REQUEST_URI}} [R=302,L]",
                h.name
            );
        } else {
            let _ = writeln!(
                c,
                "    Redirect 302 / \"https://{}{port_part}/\"",
                h.name
            );
        }
        let _ = writeln!(c, "</VirtualHost>\n");
        return;
    }

    let _ = writeln!(c, "    DocumentRoot \"{root}\"");
    let _ = writeln!(
        c,
        "    <Directory \"{root}\">\n        Options Indexes FollowSymLinks\n        AllowOverride All\n        Require all granted\n    </Directory>"
    );

    if let Some(py_port) = py_port {
        let mount = python::normalize_mount_path(&h.python.mount_path);
        let proto = if ssl.is_some() { "https" } else { "http" };
        let _ = writeln!(c, "    ProxyPreserveHost On");
        let _ = writeln!(c, "    SetEnv proxy-initial-not-pooled 1");
        let _ = writeln!(c, "    SetEnv proxy-nokeepalive 1");
        if has_headers {
            let _ = writeln!(c, "    RequestHeader set X-Forwarded-Proto \"{proto}\"");
            let _ = writeln!(c, "    RequestHeader set X-Forwarded-Port \"{port}\"");
        }
        // Keep phpMyAdmin and Nivora LAN Portal accessible even when Python is mounted at "/"
        let _ = writeln!(c, "    ProxyPass \"/__nivora__\" !");
        let _ = writeln!(c, "    ProxyPass \"/nivora-ca.crt\" !");
        let _ = writeln!(c, "    ProxyPass \"/phpmyadmin\" !");
        let _ = writeln!(c, "    ProxyPass \"/phpMyAdmin\" !");

        if mount == "/" {
            let _ = writeln!(
                c,
                "    ProxyPass \"/\" \"http://127.0.0.1:{py_port}/\" upgrade=websocket disablereuse=On retry=0 timeout=300"
            );
            let _ = writeln!(c, "    ProxyPassReverse \"/\" \"http://127.0.0.1:{py_port}/\"");
        } else {
            if let Some(pool) = pool {
                let _ = writeln!(
                    c,
                    "    <FilesMatch \"\\.php$\">\n        <If \"-f %{{REQUEST_FILENAME}}\">\n            SetHandler \"proxy:balancer://{pool}/\"\n        </If>\n    </FilesMatch>"
                );
            }
            if h.python.strip_prefix {
                let _ = writeln!(
                    c,
                    "    ProxyPass \"{mount}/\" \"http://127.0.0.1:{py_port}/\" upgrade=websocket disablereuse=On retry=0 timeout=300"
                );
                let _ = writeln!(
                    c,
                    "    ProxyPassReverse \"{mount}/\" \"http://127.0.0.1:{py_port}/\""
                );
                let _ = writeln!(
                    c,
                    "    ProxyPass \"{mount}\" \"http://127.0.0.1:{py_port}/\" upgrade=websocket disablereuse=On retry=0 timeout=300"
                );
                let _ = writeln!(
                    c,
                    "    ProxyPassReverse \"{mount}\" \"http://127.0.0.1:{py_port}/\""
                );
            } else {
                let _ = writeln!(
                    c,
                    "    ProxyPass \"{mount}\" \"http://127.0.0.1:{py_port}{mount}\" upgrade=websocket disablereuse=On retry=0 timeout=300"
                );
                let _ = writeln!(
                    c,
                    "    ProxyPassReverse \"{mount}\" \"http://127.0.0.1:{py_port}{mount}\""
                );
            }
        }
    } else if let Some(pool) = pool {
        let _ = writeln!(
            c,
            "    <FilesMatch \"\\.php$\">\n        <If \"-f %{{REQUEST_FILENAME}}\">\n            SetHandler \"proxy:balancer://{pool}/\"\n        </If>\n    </FilesMatch>"
        );
    }

    if let Some((crt, key)) = ssl {
        let _ = writeln!(c, "    SSLEngine on");
        let _ = writeln!(c, "    SSLCertificateFile \"{}\"", slash(crt));
        let _ = writeln!(c, "    SSLCertificateKeyFile \"{}\"", slash(key));
        let _ = writeln!(c, "    ErrorDocument 400 {HTTPS_PORT_400_DOC}");
    }
    let _ = writeln!(c, "</VirtualHost>\n");
}
