#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Nivora - a MAMP PRO style local web server manager for Windows (Apache, PHP, MySQL, Python).

mod apache;
mod certs;
mod config;
mod dns;
mod hostsfile;
mod icon;
mod lan_portal;
mod mdns;
mod mysql;
mod netinfo;
mod paths;
mod php;
mod phpmyadmin;
mod process;
mod python;
mod services;
mod sites;
mod stacks;
mod tunnel;
mod ui;

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Elevated helper mode: `nivora.exe --apply-hosts <block-file>`
    if args.len() >= 3 && args[1] == "--apply-hosts" {
        std::process::exit(hostsfile::apply_block_file(std::path::Path::new(&args[2])));
    }

    if let Err(e) = paths::ensure_dirs() {
        fatal(&format!(
            "Cannot create the data folder {}:\n{e}",
            paths::data_dir().display()
        ));
    }

    // Single instance: two copies would fight over the same ports.
    let _instance_lock = match std::net::TcpListener::bind(("127.0.0.1", 47_831)) {
        Ok(l) => l,
        Err(_) => fatal("Nivora is already running. / โปรแกรม Nivora กำลังทำงานอยู่แล้ว"),
    };

    if let Err(e) = ui::run() {
        fatal(&format!("Nivora could not start its window:\n{e}"));
    }
}

fn fatal(msg: &str) -> ! {
    rfd::MessageDialog::new()
        .set_title("Nivora")
        .set_description(msg)
        .set_level(rfd::MessageLevel::Error)
        .show();
    std::process::exit(1);
}

#[cfg(test)]
mod e2e_tests {
    use super::*;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    #[test]
    fn stack_discovery_and_live_http_https_php_python_lan_vhost() {
        let _ = paths::ensure_dirs();
        let inv = stacks::scan(&[]);
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        if manifest_dir.join("Apache24").exists() {
            assert!(
                !inv.apache.is_empty(),
                "expected bundled Apache24 to be discovered"
            );
            assert!(!inv.php.is_empty(), "expected bundled PHP to be discovered");
            assert!(!inv.mysql.is_empty(), "expected bundled MySQL to be discovered");
        } else if inv.apache.is_empty() || inv.php.is_empty() {
            return;
        }
        eprintln!(
            "Discovered stacks -> Apache: {}, PHP: {}, MySQL: {}, Python: {}",
            inv.apache[0].version,
            inv.php[0].version,
            inv.mysql[0].version,
            inv.python.first().map(|s| s.version.as_str()).unwrap_or("none")
        );
        let apache_stack = &inv.apache[0];
        let php_stack = &inv.php[0];
        apache::check_modules(apache_stack).expect("required Apache modules present");

        let test_dir = std::env::temp_dir().join(format!(
            "nivora_e2e_{}",
            time::OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        let site1 = test_dir.join("localhost");
        let site_web = test_dir.join("www.mywebsite.test");
        let site_hr = test_dir.join("www.hr.test");
        let py_site = test_dir.join("myproject.test");
        std::fs::create_dir_all(&site1).unwrap();
        std::fs::create_dir_all(&site_web).unwrap();
        std::fs::create_dir_all(&site_hr).unwrap();
        sites::create_python_site_folder(&py_site, "myproject.test").unwrap();

        std::fs::write(
            site1.join("index.php"),
            "<?php echo 'LOCAL|' . PHP_VERSION . '|' . (extension_loaded('mysqli') ? 'mysqli' : 'no');",
        )
        .unwrap();
        std::fs::write(
            site_web.join("index.php"),
            "<?php echo 'MYWEB|' . ($_SERVER['HTTP_HOST'] ?? '') . '|' . ((!empty($_SERVER['HTTPS']) && $_SERVER['HTTPS'] !== 'off') ? 'HTTPS' : 'HTTP');",
        )
        .unwrap();
        std::fs::write(
            site_hr.join("index.php"),
            "<?php echo 'HR|' . ($_SERVER['HTTP_HOST'] ?? '') . '|' . ((!empty($_SERVER['HTTPS']) && $_SERVER['HTTPS'] !== 'off') ? 'HTTPS' : 'HTTP');",
        )
        .unwrap();

        let http_port = 18_880u16;
        let https_port = 18_843u16;
        let fcgi_port = 19_180u16;
        let py_port = 15_180u16;
        let web_lan_port = 18_851u16;
        let hr_lan_port = 18_852u16;
        let lan_ips = vec!["192.168.1.50".to_string()];

        let py_host = config::Host {
            name: "myproject.test".into(),
            docroot: py_site.clone(),
            kind: config::HostKind::Python,
            python: config::PythonApp {
                mount_path: "/".into(),
                port: py_port,
                auto_start: true,
                ..Default::default()
            },
            ssl: true,
            lan_port: 18_853,
            enabled: true,
            ..Default::default()
        };

        let mut settings = config::Settings::default();
        settings.http_port = http_port;
        settings.https_port = https_port;
        settings.listen_lan = true;
        settings.lan_default_host = config::LAN_PORTAL_HOST.into();
        settings.hosts = vec![
            config::Host {
                name: "localhost".into(),
                docroot: site1.clone(),
                ssl: true,
                lan_port: 18_850,
                enabled: true,
                ..Default::default()
            },
            config::Host {
                name: "www.mywebsite.test".into(),
                docroot: site_web.clone(),
                ssl: true,
                force_https: true,
                lan_port: web_lan_port,
                enabled: true,
                ..Default::default()
            },
            config::Host {
                name: "www.hr.test".into(),
                docroot: site_hr.clone(),
                ssl: true,
                force_https: true,
                lan_port: hr_lan_port,
                enabled: true,
                ..Default::default()
            },
            py_host.clone(),
        ];

        let lan_ports = settings.configured_lan_ports();
        let ini = php::write_ini(php_stack, &settings).expect("write php.ini");
        let mut certs_map = HashMap::new();
        for h in &settings.hosts {
            let mut names = settings.effective_host_names(h);
            names.extend(netinfo::lan_wildcard_aliases(&h.name, &lan_ips));
            names.extend(lan_ips.clone());
            let pair = certs::ensure_host_cert(&names).expect("generate SSL cert");
            certs_map.insert(h.name.clone(), pair);
        }
        let mut portal_names = vec!["nivora.lan".to_string()];
        portal_names.extend(lan_ips.clone());
        certs_map.insert(
            config::LAN_PORTAL_HOST.into(),
            certs::ensure_host_cert(&portal_names).expect("generate portal SSL cert"),
        );

        let pma_dir = phpmyadmin::find_dir();
        lan_portal::generate_portal(&settings, &lan_ports, &lan_ips, pma_dir.is_some(), true)
            .expect("generate LAN portal");

        let pool_name = php::pool_name(&php_stack.version);
        // Intentionally use a SINGLE php-cgi worker to verify `disablereuse=On` never deadlocks!
        let pools = vec![apache::PoolPlan {
            version: php_stack.version.clone(),
            name: pool_name.clone(),
            ports: vec![fcgi_port],
        }];
        let mut host_map = HashMap::new();
        host_map.insert("localhost".into(), pool_name.clone());
        host_map.insert("www.mywebsite.test".into(), pool_name.clone());
        host_map.insert("www.hr.test".into(), pool_name.clone());

        let mut py_ports = HashMap::new();
        py_ports.insert("myproject.test".into(), py_port);

        settings.pma_auto_login = false;
        if let Some(d) = &pma_dir {
            phpmyadmin::configure(d, &settings).expect("configure phpMyAdmin");
        }
        let pma_arg = pma_dir.as_deref().map(|d| (d, pool_name.as_str()));

        let conf = format!(
            "DefaultRuntimeDir \"{}\"\r\n{}",
            paths::slash(&test_dir),
            apache::generate(
                &settings,
                apache_stack,
                &pools,
                &host_map,
                &py_ports,
                &certs_map,
                pma_arg,
                &lan_ips,
                &lan_ports,
            )
            .replace("0.0.0.0:", "127.0.0.1:")
            .replace(
                &paths::slash(&paths::run_dir().join("httpd.pid")),
                &paths::slash(&test_dir.join("httpd.pid")),
            )
            .replace(
                &paths::slash(&paths::run_dir().join("ssl_scache")),
                &paths::slash(&test_dir.join("ssl_scache")),
            )
        );
        let conf_file = test_dir.join("httpd.conf");
        std::fs::write(&conf_file, conf).unwrap();

        let (ok, out) = process::run_capture(
            process::hidden(apache_stack.httpd())
                .arg("-t")
                .arg("-f")
                .arg(&conf_file)
                .current_dir(&apache_stack.path),
        )
        .unwrap();
        assert!(ok, "httpd -t failed: {out}");

        let job = process::Job::new().unwrap();
        let mut php_child = php::spawn_worker(php_stack, &ini, fcgi_port).unwrap();
        job.assign(&php_child);

        let py_child = if let Some(py_stack) = inv.python.first() {
            let c = python::spawn_app(&py_host, &py_stack.python_exe(), py_port).unwrap();
            job.assign(&c);
            Some(c)
        } else {
            None
        };

        let mut httpd_child = process::hidden(apache_stack.httpd())
            .arg("-f")
            .arg(&conf_file)
            .current_dir(&apache_stack.path)
            .spawn()
            .unwrap();
        job.assign(&httpd_child);

        let deadline = Instant::now() + Duration::from_secs(30);
        while !process::port_bound_loopback(fcgi_port)
            || !process::port_open(http_port)
            || !process::port_open(https_port)
            || !process::port_open(web_lan_port)
            || !process::port_open(hr_lan_port)
            || (py_child.is_some() && !process::port_bound_loopback(py_port))
        {
            assert!(Instant::now() < deadline, "Servers failed to open test ports");
            std::thread::sleep(Duration::from_millis(120));
        }

        let curl = apache_stack.path.join("bin").join("curl.exe");
        let ca_str = certs::ca_cert_path().to_str().unwrap().to_string();

        // 1. Fire 6 repeated requests against `localhost` (`127.0.0.1`) on a single php-cgi worker
        for _ in 0..6 {
            let (_, body1) = process::run_capture(
                process::hidden(&curl).args(["-sS", &format!("http://127.0.0.1:{http_port}/")]),
            )
            .unwrap();
            assert!(
                body1.starts_with("LOCAL|") && body1.ends_with("|mysqli"),
                "unexpected localhost body: {body1}"
            );
        }

        // 2. Direct LAN IP `http://192.168.1.50/` AND `https://192.168.1.50/` (strict CA check!)
        //    must BOTH succeed and serve the Nivora LAN Portal listing ALL configured sites!
        let (_, portal_http) = process::run_capture(process::hidden(&curl).args([
            "-sS",
            "-H",
            "Host: 192.168.1.50",
            &format!("http://127.0.0.1:{http_port}/"),
        ]))
        .unwrap();
        assert!(
            portal_http.contains("Nivora LAN Server Portal")
                && portal_http.contains("www.mywebsite.test")
                && portal_http.contains("www.hr.test"),
            "LAN Portal HTTP missing multi-site listing: {}",
            &portal_http[..portal_http.len().min(500)]
        );

        let (tls_ok, portal_https) = process::run_capture(process::hidden(&curl).args([
            "-sS",
            "--cacert",
            &ca_str,
            &format!("https://127.0.0.1:{https_port}/__nivora__/"),
        ]))
        .unwrap();
        assert!(
            tls_ok && portal_https.contains("Nivora LAN Server Portal"),
            "LAN Portal HTTPS strict CA check failed: {portal_https}"
        );

        // 3. MULTIPLE sites directly via LAN IP + Dedicated Ports (`127.0.0.1:18851` & `:18852`)
        //    with strict `--cacert` verification (proves NO "Not secure" & NO "1-link-only" limit!)
        let (ok_p1, web_by_ip) = process::run_capture(process::hidden(&curl).args([
            "-sS",
            "--cacert",
            &ca_str,
            &format!("https://127.0.0.1:{web_lan_port}/"),
        ]))
        .unwrap();
        assert!(
            ok_p1 && web_by_ip.trim() == format!("MYWEB|127.0.0.1:{web_lan_port}|HTTPS"),
            "MYWEB dedicated LAN port failed: {web_by_ip}"
        );

        let (ok_p2, hr_by_ip) = process::run_capture(process::hidden(&curl).args([
            "-sS",
            "--cacert",
            &ca_str,
            &format!("https://127.0.0.1:{hr_lan_port}/"),
        ]))
        .unwrap();
        assert!(
            ok_p2 && hr_by_ip.trim() == format!("HR|127.0.0.1:{hr_lan_port}|HTTPS"),
            "HR dedicated LAN port failed: {hr_by_ip}"
        );

        // 4. `www.mywebsite.test`, automatic bare `mywebsite.test`, automatic organizational LAN `.local` (`mywebsite.local`, `hr.local`),
        //    AND non-colliding `www.mywebsite.<IP>.sslip.io` vs `www.hr.<IP>.sslip.io`
        for (domain, prefix) in [
            ("www.mywebsite.test", "MYWEB"),
            ("mywebsite.test", "MYWEB"),
            ("mywebsite.local", "MYWEB"),
            ("hr.local", "HR"),
            ("www.mywebsite.192.168.1.50.sslip.io", "MYWEB"),
            ("www.hr.192.168.1.50.sslip.io", "HR"),
        ] {
            let (ok_d, body) = process::run_capture(process::hidden(&curl).args([
                "-sS",
                "--cacert",
                &ca_str,
                "--resolve",
                &format!("{domain}:{https_port}:127.0.0.1"),
                &format!("https://{domain}:{https_port}/"),
            ]))
            .unwrap();
            assert!(
                ok_d && body.trim() == format!("{prefix}|{domain}:{https_port}|HTTPS"),
                "HTTPS domain {domain} failed: {body}"
            );
        }

        // 5. Verify `force_https` redirect preserves incoming LAN host (`sslip.io` / IP) instead of
        //    redirecting to dead `www.mywebsite.test`, while `/nivora-ca.crt` stays reachable over plain HTTP!
        let (_, redir_headers) = process::run_capture(process::hidden(&curl).args([
            "-sSI",
            "--resolve",
            &format!("www.mywebsite.192.168.1.50.sslip.io:{http_port}:127.0.0.1"),
            &format!("http://www.mywebsite.192.168.1.50.sslip.io:{http_port}/check"),
        ]))
        .unwrap();
        assert!(
            redir_headers
                .to_lowercase()
                .contains(&format!("location: https://www.mywebsite.192.168.1.50.sslip.io:{https_port}/check")),
            "expected host-preserving HTTPS redirect, got:\n{redir_headers}"
        );

        let (_, ca_download) = process::run_capture(process::hidden(&curl).args([
            "-sS",
            "--resolve",
            &format!("www.mywebsite.192.168.1.50.sslip.io:{http_port}:127.0.0.1"),
            &format!("http://www.mywebsite.192.168.1.50.sslip.io:{http_port}/nivora-ca.crt"),
        ]))
        .unwrap();
        assert!(
            ca_download.contains("BEGIN CERTIFICATE"),
            "expected /nivora-ca.crt over plain HTTP even when force_https is enabled, got: {ca_download}"
        );

        let (_, ps1_download) = process::run_capture(process::hidden(&curl).args([
            "-sS",
            &format!("http://127.0.0.1:{http_port}/__nivora__/setup.ps1"),
        ]))
        .unwrap();
        assert!(
            ps1_download.contains("Import-Certificate") && ps1_download.contains("www.mywebsite.test"),
            "expected /__nivora__/setup.ps1 PowerShell setup script, got: {}",
            &ps1_download[..ps1_download.len().min(400)]
        );

        // 6. Verify managed Python web project over HTTPS (`https://myproject.test/xxxxx/data.json` AND HTML `/`)
        if py_child.is_some() {
            let (ok_py, py_https) = process::run_capture(process::hidden(&curl).args([
                "-sS",
                "--cacert",
                &ca_str,
                "--resolve",
                &format!("myproject.test:{https_port}:127.0.0.1"),
                &format!("https://myproject.test:{https_port}/xxxxx/data.json"),
            ]))
            .unwrap();
            assert!(
                ok_py && py_https.contains("\"/xxxxx/data.json\"") && py_https.contains("\"https\""),
                "unexpected Python HTTPS response: {py_https}"
            );

            let (ok_py_html, py_html) = process::run_capture(process::hidden(&curl).args([
                "-sS",
                "--cacert",
                &ca_str,
                "--resolve",
                &format!("myproject.test:{https_port}:127.0.0.1"),
                &format!("https://myproject.test:{https_port}/xxxxx/"),
            ]))
            .unwrap();
            assert!(
                ok_py_html && py_html.contains("Python Web Project is running!"),
                "unexpected Python HTML response: {py_html}"
            );
        }

        if pma_dir.is_some() {
            let (_, pma_body) = process::run_capture(process::hidden(&curl).args([
                "-sS",
                "-L",
                &format!("http://127.0.0.1:{http_port}/phpmyadmin/"),
            ]))
            .unwrap();
            assert!(
                pma_body.contains("phpMyAdmin") && !pma_body.contains("Fatal error"),
                "unexpected phpMyAdmin response: {}",
                &pma_body[..pma_body.len().min(600)]
            );
        }

        job.terminate();
        let _ = httpd_child.kill();
        let _ = php_child.kill();
        if let Some(mut c) = py_child {
            let _ = c.kill();
        }
        let _ = std::fs::remove_dir_all(&test_dir);
    }
}
