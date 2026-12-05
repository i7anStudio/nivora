//! Local HTTPS: a private root CA (trusted in the current user's Windows certificate
//! store) that signs one certificate per host - the same idea as `mkcert`.

use std::path::PathBuf;

use anyhow::Context;
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose,
    IsCa, KeyPair, KeyUsagePurpose,
};
use time::{Duration, OffsetDateTime};

use crate::paths;
use crate::process::{hidden, run_capture};

fn ca_crt() -> PathBuf {
    paths::certs_dir().join("nivora-root-ca.crt")
}
fn ca_key() -> PathBuf {
    paths::certs_dir().join("nivora-root-ca.key")
}
fn ca_name_file() -> PathBuf {
    paths::certs_dir().join("nivora-root-ca.name")
}

pub fn ca_cert_path() -> PathBuf {
    ca_crt()
}

pub fn ca_exists() -> bool {
    ca_crt().exists() && ca_key().exists()
}

/// Common name of the CA (unique per machine so several PCs don't clash).
pub fn ca_common_name() -> String {
    if let Ok(s) = std::fs::read_to_string(ca_name_file()) {
        if !s.trim().is_empty() {
            return s.trim().to_string();
        }
    }
    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
    format!("Nivora Local Development CA ({host})")
}

/// Create the root CA if it does not exist. Returns true when newly created.
pub fn ensure_ca() -> anyhow::Result<bool> {
    if ca_exists() {
        return Ok(false);
    }
    std::fs::create_dir_all(paths::certs_dir())?;
    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
    let stamp = OffsetDateTime::now_utc().unix_timestamp();
    let cn = format!("Nivora Local Development CA ({host} {stamp})");

    let mut params = CertificateParams::new(Vec::<String>::new())?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, cn.clone());
    dn.push(DnType::OrganizationName, "Nivora local development");
    params.distinguished_name = dn;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    let now = OffsetDateTime::now_utc();
    params.not_before = now - Duration::days(1);
    params.not_after = now + Duration::days(3650);

    let key = KeyPair::generate()?;
    let cert = params.self_signed(&key)?;
    std::fs::write(ca_crt(), cert.pem())?;
    std::fs::write(ca_key(), key.serialize_pem())?;
    std::fs::write(ca_name_file(), &cn)?;
    Ok(true)
}

fn load_ca() -> anyhow::Result<(Certificate, KeyPair)> {
    let key_pem = std::fs::read_to_string(ca_key()).context("reading CA key")?;
    let crt_pem = std::fs::read_to_string(ca_crt()).context("reading CA certificate")?;
    let key = KeyPair::from_pem(&key_pem)?;
    let params = CertificateParams::from_ca_cert_pem(&crt_pem)?;
    let cert = params.self_signed(&key)?;
    Ok((cert, key))
}

fn file_stem(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Certificate + key for a host (first name = CN, all names in SAN).
/// Re-issued automatically when the names change or the CA was regenerated.
pub fn ensure_host_cert(names: &[String]) -> anyhow::Result<(PathBuf, PathBuf)> {
    ensure_ca()?;
    let dir = paths::certs_dir().join("hosts");
    std::fs::create_dir_all(&dir)?;
    let stem = file_stem(&names[0]);
    let crt = dir.join(format!("{stem}.crt"));
    let key = dir.join(format!("{stem}.key"));
    let meta = dir.join(format!("{stem}.names"));

    let mut want: Vec<String> = names.to_vec();
    if names.iter().any(|n| n == "localhost") {
        want.push("127.0.0.1".into());
        want.push("::1".into());
    }
    let wanted_meta = want.join(",");

    let ca_mtime = std::fs::metadata(ca_crt()).and_then(|m| m.modified()).ok();
    let crt_mtime = std::fs::metadata(&crt).and_then(|m| m.modified()).ok();
    let fresh = crt.exists()
        && key.exists()
        && std::fs::read_to_string(&meta)
            .map(|s| s == wanted_meta)
            .unwrap_or(false)
        && matches!((ca_mtime, crt_mtime), (Some(a), Some(b)) if b >= a);
    if fresh {
        return Ok((crt, key));
    }

    let (ca_cert, ca_keypair) = load_ca()?;
    let mut params = CertificateParams::new(want.clone())?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, names[0].clone());
    dn.push(DnType::OrganizationName, "Nivora local development");
    params.distinguished_name = dn;
    params.is_ca = IsCa::NoCa;
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let now = OffsetDateTime::now_utc();
    params.not_before = now - Duration::days(1);
    params.not_after = now + Duration::days(825);

    let leaf_key = KeyPair::generate()?;
    let leaf = params.signed_by(&leaf_key, &ca_cert, &ca_keypair)?;
    std::fs::write(&crt, leaf.pem())?;
    std::fs::write(&key, leaf_key.serialize_pem())?;
    std::fs::write(&meta, wanted_meta)?;
    Ok((crt, key))
}

/// Is the CA present in the current user's "Trusted Root Certification Authorities"?
pub fn is_trusted() -> bool {
    if !ca_exists() {
        return false;
    }
    let cn = ca_common_name();
    match run_capture(hidden("certutil").args(["-user", "-store", "Root", &cn])) {
        Ok((ok, out)) => ok && out.contains(&cn),
        Err(_) => false,
    }
}

/// Add the CA to the user's trusted roots (Windows shows a confirmation dialog).
/// Chrome, Edge and other apps that use the Windows store will then trust every host.
pub fn trust_ca() -> anyhow::Result<()> {
    ensure_ca()?;
    let (ok, out) = run_capture(
        hidden("certutil")
            .args(["-user", "-addstore", "Root"])
            .arg(ca_crt()),
    )?;
    if !ok {
        anyhow::bail!("certutil failed (did you press 'No'?):\n{}", out.trim());
    }
    Ok(())
}

pub fn untrust_ca() {
    let cn = ca_common_name();
    let _ = run_capture(hidden("certutil").args(["-user", "-delstore", "Root", &cn]));
}

/// Remove CA + all host certificates; a new CA is created on next use.
pub fn regenerate_ca() -> anyhow::Result<()> {
    untrust_ca();
    let _ = std::fs::remove_dir_all(paths::certs_dir());
    std::fs::create_dir_all(paths::certs_dir())?;
    ensure_ca()?;
    Ok(())
}
