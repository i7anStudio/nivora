#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Nivora - a MAMP PRO style local web server manager for Windows.

mod apache;
mod certs;
mod config;
mod hostsfile;
mod icon;
mod mysql;
mod paths;
mod php;
mod phpmyadmin;
mod process;
mod services;
mod sites;
mod stacks;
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
    fn stack_discovery_and_live_http_https_php_vhost() {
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
            // Skip live server smoke test on CI runners where stacks are not bundled
            return;
        }
        eprintln!(
            "Discovered stacks -> Apache: {}, PHP: {}, MySQL: {}",
            inv.apache[0].version, inv.php[0].version, inv.mysql[0].version
        );
        let apache_stack = &inv.apache[0];
        let php_stack = &inv.php[0];
        apache::check_modules(apache_stack).expect("required Apache modules present");

        let test_dir = std::env::temp_dir().join(format!(
            "nivora_e2e_{}",
            time::OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        let site1 = test_dir.join("localhost");
        let site2 = test_dir.join("myshop.test");
        std::fs::create_dir_all(&site1).unwrap();
        std::fs::create_dir_all(&site2).unwrap();
        std::fs::write(
            site1.join("index.php"),
            "<?php echo 'LOCAL|' . PHP_VERSION . '|' . (extension_loaded('mysqli') ? 'mysqli' : 'no');",
        )
        .unwrap();
        std::fs::write(
            site2.join("index.php"),
            "<?php echo 'SHOP|' . ($_SERVER['HTTP_HOST'] ?? '') . '|' . ((!empty($_SERVER['HTTPS']) && $_SERVER['HTTPS'] !== 'off') ? 'HTTPS' : 'HTTP');",
        )
        .unwrap();

        let http_port = 18_880u16;
        let https_port = 18_843u16;
        let fcgi_port = 19_180u16;

        let mut settings = config::Settings::default();
        settings.http_port = http_port;
        settings.https_port = https_port;
        settings.hosts = vec![
            config::Host {
                name: "localhost".into(),
                docroot: site1.clone(),
                ssl: true,
                enabled: true,
                ..Default::default()
            },
            config::Host {
                name: "myshop.test".into(),
                aliases: vec!["www.myshop.test".into()],
                docroot: site2.clone(),
                ssl: true,
                enabled: true,
                ..Default::default()
            },
        ];

        let ini = php::write_ini(php_stack, &settings).expect("write php.ini");
        let mut certs_map = HashMap::new();
        for h in &settings.hosts {
            let pair = certs::ensure_host_cert(&h.all_names()).expect("generate SSL cert");
            certs_map.insert(h.name.clone(), pair);
        }

        let pool_name = php::pool_name(&php_stack.version);
        let pools = vec![apache::PoolPlan {
            version: php_stack.version.clone(),
            name: pool_name.clone(),
            ports: vec![fcgi_port],
        }];
        let mut host_map = HashMap::new();
        host_map.insert("localhost".into(), pool_name.clone());
        host_map.insert("myshop.test".into(), pool_name.clone());

        settings.pma_auto_login = false;
        let pma_dir = phpmyadmin::find_dir();
        if let Some(d) = &pma_dir {
            phpmyadmin::configure(d, &settings).expect("configure phpMyAdmin");
        }
        let pma_arg = pma_dir.as_deref().map(|d| (d, pool_name.as_str()));

        let conf = apache::generate(&settings, apache_stack, &pools, &host_map, &certs_map, pma_arg)
            .replace(
                &paths::slash(&paths::run_dir().join("httpd.pid")),
                &paths::slash(&test_dir.join("httpd.pid")),
            )
            .replace(
                &paths::slash(&paths::run_dir().join("ssl_scache")),
                &paths::slash(&test_dir.join("ssl_scache")),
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

        let mut httpd_child = process::hidden(apache_stack.httpd())
            .arg("-f")
            .arg(&conf_file)
            .current_dir(&apache_stack.path)
            .spawn()
            .unwrap();
        job.assign(&httpd_child);

        let deadline = Instant::now() + Duration::from_secs(20);
        while !process::port_open(fcgi_port)
            || !process::port_open(http_port)
            || !process::port_open(https_port)
        {
            assert!(Instant::now() < deadline, "Servers failed to open test ports");
            std::thread::sleep(Duration::from_millis(100));
        }

        let curl = apache_stack.path.join("bin").join("curl.exe");
        let (_, body1) = process::run_capture(
            process::hidden(&curl).args(["-sS", &format!("http://127.0.0.1:{http_port}/")]),
        )
        .unwrap();
        assert!(
            body1.starts_with("LOCAL|") && body1.ends_with("|mysqli"),
            "unexpected localhost body: {body1}"
        );

        let (_, body2) = process::run_capture(process::hidden(&curl).args([
            "-sS",
            "--cacert",
            certs::ca_cert_path().to_str().unwrap(),
            "--resolve",
            &format!("myshop.test:{https_port}:127.0.0.1"),
            &format!("https://myshop.test:{https_port}/"),
        ]))
        .unwrap();
        assert_eq!(body2.trim(), format!("SHOP|myshop.test:{https_port}|HTTPS"));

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
        let _ = std::fs::remove_dir_all(&test_dir);
    }
}
