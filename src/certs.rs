//! Local HTTPS: a private root CA (trusted in Windows's certificate store)
//! that signs standards-compliant X.509 v3 certificates per host (and LAN IP) - similar to `mkcert`.

use std::path::PathBuf;
use std::time::SystemTime;

use anyhow::Context;
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose,
    IsCa, KeyPair, KeyUsagePurpose,
};
use time::{Duration, OffsetDateTime};

use crate::paths;
use crate::process::{hidden, run_capture};

/// Bump when X.509 extension layout changes so existing leaf certs are transparently upgraded.
const CERT_SCHEMA: &str = "v2";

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

/// Common name of the CA (unique per machine so several PCs on a LAN don't clash).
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

fn load_ca() -> anyhow::Result<(Certificate, KeyPair, String)> {
    let key_pem = std::fs::read_to_string(ca_key()).context("reading CA key")?;
    let crt_pem = std::fs::read_to_string(ca_crt()).context("reading CA certificate")?;
    let key = KeyPair::from_pem(&key_pem)?;
    let params = CertificateParams::from_ca_cert_pem(&crt_pem)?;
    let cert = params.self_signed(&key)?;
    Ok((cert, key, crt_pem))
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

/// Certificate + key for a host (first name = CN, all DNS names & IPs in Subject Alternative Name).
/// Re-issued automatically when SANs change, schema upgrades, CA changes, or < 35 days remain.
pub fn ensure_host_cert(names: &[String]) -> anyhow::Result<(PathBuf, PathBuf)> {
    ensure_ca()?;
    let dir = paths::certs_dir().join("hosts");
    std::fs::create_dir_all(&dir)?;
    let primary = names.first().map(String::as_str).unwrap_or("localhost");
    let stem = file_stem(primary);
    let crt = dir.join(format!("{stem}.crt"));
    let key = dir.join(format!("{stem}.key"));
    let meta = dir.join(format!("{stem}.names"));

    let mut want: Vec<String> = Vec::new();
    for n in names {
        let trimmed = n.trim();
        if !trimmed.is_empty() && !want.iter().any(|x| x.eq_ignore_ascii_case(trimmed)) {
            want.push(trimmed.to_string());
        }
    }
    // Always include loopback IPs so direct loopback tests never fail SAN checks.
    for lo in ["127.0.0.1", "::1"] {
        if !want.iter().any(|x| x == lo) {
            want.push(lo.to_string());
        }
    }
    let wanted_meta = format!("{CERT_SCHEMA}|{}", want.join(","));

    let ca_mtime = std::fs::metadata(ca_crt()).and_then(|m| m.modified()).ok();
    let crt_mtime = std::fs::metadata(&crt).and_then(|m| m.modified()).ok();
    let not_too_old = crt_mtime
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .map(|age| age < std::time::Duration::from_secs(360 * 86_400))
        .unwrap_or(false);

    let fresh = crt.exists()
        && key.exists()
        && not_too_old
        && std::fs::read_to_string(&meta)
            .map(|s| s == wanted_meta)
            .unwrap_or(false)
        && matches!((ca_mtime, crt_mtime), (Some(a), Some(b)) if b >= a);
    if fresh {
        return Ok((crt, key));
    }

    let (ca_cert, ca_keypair, ca_pem) = load_ca()?;
    let mut params = CertificateParams::new(want)?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, primary.to_string());
    dn.push(DnType::OrganizationName, "Nivora local development");
    params.distinguished_name = dn;
    params.is_ca = IsCa::ExplicitNoCa;
    params.use_authority_key_identifier_extension = true;
    // ECDSA P-256 leaf certificates use DigitalSignature (RFC 5480 §3).
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    // Stay strictly under the 398-day maximum TLS leaf lifetime enforced by modern browsers & Apple/Chromium.
    let now = OffsetDateTime::now_utc();
    params.not_before = now - Duration::days(1);
    params.not_after = now + Duration::days(397);

    let leaf_key = KeyPair::generate()?;
    let leaf = params.signed_by(&leaf_key, &ca_cert, &ca_keypair)?;
    let full_chain = format!("{}{}", leaf.pem(), ca_pem);
    std::fs::write(&crt, full_chain)?;
    std::fs::write(&key, leaf_key.serialize_pem())?;
    std::fs::write(&meta, wanted_meta)?;
    Ok((crt, key))
}

/// Is the CA present in either Current User or Local Machine "Trusted Root Certification Authorities"?
pub fn is_trusted() -> bool {
    if !ca_exists() {
        return false;
    }
    let cn = ca_common_name();
    let user_ok = run_capture(hidden("certutil").args(["-user", "-store", "Root", &cn]))
        .map(|(ok, out)| ok && out.contains(&cn))
        .unwrap_or(false);
    if user_ok {
        return true;
    }
    run_capture(hidden("certutil").args(["-store", "Root", &cn]))
        .map(|(ok, out)| ok && out.contains(&cn))
        .unwrap_or(false)
}

/// Add the CA to Windows's trusted roots.
/// Tries machine-wide store silently first (succeeds when running as Administrator without dialog),
/// then falls back to Current User store (shows Windows's standard Yes/No trust dialog).
pub fn trust_ca() -> anyhow::Result<()> {
    ensure_ca()?;
    if let Ok((true, _)) = run_capture(hidden("certutil").args(["-addstore", "Root"]).arg(ca_crt())) {
        return Ok(());
    }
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
    let _ = run_capture(hidden("certutil").args(["-delstore", "Root", &cn]));
}

/// Remove CA + all host certificates; a new CA is created on next use.
pub fn regenerate_ca() -> anyhow::Result<()> {
    untrust_ca();
    let _ = std::fs::remove_dir_all(paths::certs_dir());
    std::fs::create_dir_all(paths::certs_dir())?;
    ensure_ca()?;
    Ok(())
}
