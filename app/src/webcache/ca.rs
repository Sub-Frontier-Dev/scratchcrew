//! The certificate authority of the web cache, and the bundle that clients trust.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use base64::Engine;
use hudsucker::rcgen::{BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose, date_time_ymd};
use hudsucker::rustls::pki_types::CertificateDer;

pub const KEY_FILE: &str = "web-cache-ca.key";
pub const CERT_FILE: &str = "web-cache-ca.pem";
pub const BUNDLE_FILE: &str = "web-cache-ca-bundle.pem";

pub struct Authority {
    pub issuer: Issuer<'static, KeyPair>,
    pub cert_pem: String,
}

/// Read the authority from `dir`, or make one. The key file is for the owner only.
pub fn load_or_create(dir: &Path) -> Result<Authority> {
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let (key_path, cert_path) = (dir.join(KEY_FILE), dir.join(CERT_FILE));
    if !key_path.exists() {
        create(&key_path, &cert_path)?;
    }
    let key_pem = std::fs::read_to_string(&key_path).with_context(|| format!("cannot read {}", key_path.display()))?;
    let cert_pem = std::fs::read_to_string(&cert_path).with_context(|| format!("cannot read {}", cert_path.display()))?;
    let key = KeyPair::from_pem(&key_pem).with_context(|| format!("bad key in {}", key_path.display()))?;
    let issuer = Issuer::from_ca_cert_pem(&cert_pem, key).with_context(|| format!("bad certificate in {}", cert_path.display()))?;
    Ok(Authority { issuer, cert_pem })
}

fn create(key_path: &Path, cert_path: &Path) -> Result<()> {
    let key = KeyPair::generate()?;
    let mut params = CertificateParams::default();
    let mut name = DistinguishedName::new();
    name.push(DnType::CommonName, format!("scratchcrew web cache {}", scratchcrew_base::paths::random_hex(4)));
    params.distinguished_name = name;
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign, KeyUsagePurpose::DigitalSignature];
    let year = i32::try_from(1970 + super::now() / 31_556_952).unwrap_or(i32::MAX - 10);
    params.not_before = date_time_ymd(year - 1, 1, 1);
    params.not_after = date_time_ymd(year + 10, 1, 1);
    let cert = params.self_signed(&key)?;
    // The key first, with create_new: two programs that start at once cannot both make one.
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(key_path).with_context(|| format!("cannot create {}", key_path.display()))?;
    file.write_all(key.serialize_pem().as_bytes())?;
    write_atomic(cert_path, cert.pem().as_bytes())
}

/// Write the CA bundle: the certificates that this computer trusts, and this authority.
/// A client that reads the bundle in place of its own store still trusts every other site.
pub fn write_bundle(dir: &Path, authority: &Authority) -> Result<PathBuf> {
    let mut text = String::new();
    for cert in system_roots() {
        text.push_str(&pem(&cert));
    }
    text.push_str(&authority.cert_pem);
    let path = dir.join(BUNDLE_FILE);
    write_atomic(&path, text.as_bytes())?;
    Ok(path)
}

/// The certificates of the system store. SSL_CERT_FILE and SSL_CERT_DIR replace it if set.
pub fn system_roots() -> Vec<CertificateDer<'static>> {
    let found = rustls_native_certs::load_native_certs();
    for error in &found.errors {
        tracing::warn!("web cache: a system certificate could not be read: {error}");
    }
    if found.certs.is_empty() {
        tracing::warn!("web cache: no system certificates found, so no upstream site is trusted");
    }
    found.certs
}

fn pem(cert: &CertificateDer<'_>) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(cert.as_ref());
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in encoded.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(line).unwrap_or_default());
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

/// Workers can read the file at any moment, so it changes in one step.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let temp = path.with_extension(format!("part-{}", scratchcrew_base::paths::random_hex(4)));
    std::fs::write(&temp, bytes).with_context(|| format!("cannot write {}", temp.display()))?;
    std::fs::rename(&temp, path).with_context(|| format!("cannot write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_authority_is_made_once_and_its_key_is_private() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-ca-{}", scratchcrew_base::paths::random_hex(6)));
        let first = load_or_create(&dir).unwrap();
        let again = load_or_create(&dir).unwrap();
        assert_eq!(first.cert_pem, again.cert_pem);
        let mode = std::fs::metadata(dir.join(KEY_FILE)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let bundle = std::fs::read_to_string(write_bundle(&dir, &first).unwrap()).unwrap();
        assert!(bundle.ends_with(&first.cert_pem));
        assert_eq!(bundle.matches("BEGIN CERTIFICATE").count(), system_roots().len() + 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
