//! Certificates that nobody vouches for, allowed by the user: an old router's, a NAS's, a lab
//! server's. Browsers let people go on past the warning; here one certificate is allowed for one
//! server, by its fingerprint.
//!
//! The usual check always comes first, and only what it refuses is looked up. The certificate must
//! then be the very one the user saw, and the server must prove, as always, that it holds its key.
//! Another certificate on that server is refused again, and said to be another: that is what an
//! impostor's looks like. There is no switch to allow them all.

use crate::{trouble, Manager};
use anyhow::{anyhow, bail, Context, Result};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, OtherError, SignatureScheme};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// A certificate allowed for a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowedCertificate {
    /// The server's name or address, without a port: the certificate is that of the computer.
    pub host: String,
    /// The certificate's SHA-256 fingerprint, in hex.
    pub sha256: String,
    /// When it was allowed, as unix seconds.
    #[serde(default)]
    pub added: u64,
}

/// A certificate that was refused, for the user to look at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefusedCertificate {
    pub host: String,
    pub sha256: String,
    /// What is wrong with it: "has expired".
    pub why: String,
    /// Another one is allowed for this server.
    pub changed: bool,
}

/// The server has another certificate than the one allowed for it.
#[derive(Debug)]
pub(crate) struct Changed;

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not the certificate that was allowed for this server")
    }
}

impl std::error::Error for Changed {}

fn host_key(host: &str) -> String {
    host.trim().trim_matches(['[', ']']).trim_end_matches('.').to_ascii_lowercase()
}

/// Bring a list of them into shape, or say what is wrong with it.
pub(crate) fn validate(list: &mut [AllowedCertificate]) -> Result<()> {
    let mut seen = HashSet::new();
    for a in list {
        a.host = host_key(&a.host);
        a.sha256 = a.sha256.chars().filter(|c| !matches!(c, ':' | ' ')).collect::<String>().to_ascii_lowercase();
        if ServerName::try_from(a.host.as_str()).is_err() {
            bail!("{:?} is not a server's name: give one server, like nas.lan, without https:// or a port", a.host);
        }
        if a.sha256.len() != 64 || !a.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("a certificate's fingerprint is its SHA-256, 64 hexadecimal digits");
        }
        if !seen.insert(a.host.clone()) {
            bail!("only one certificate can be allowed for {}", a.host);
        }
        if a.added == 0 {
            a.added = crate::now_secs();
        }
    }
    Ok(())
}

/// The authorities reIDM trusts: the web's, and the computer's own. Such stores hold ancient and
/// broken ones too.
pub(crate) fn roots() -> rustls::RootCertStore {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    roots
}

pub(crate) fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    // rustls deprecates *ring* for lacking post-quantum key exchange; the rest of reIDM's TLS
    // (reqwest) uses *ring* too, and aws-lc would need a C toolchain on every platform.
    #[allow(deprecated)]
    Arc::new(rustls::crypto::ring::default_provider())
}

#[derive(Debug)]
struct Pinned {
    usual: Arc<WebPkiServerVerifier>,
    allowed: Vec<AllowedCertificate>,
    /// Where to write down what is refused.
    refused: Option<Arc<Mutex<Option<RefusedCertificate>>>>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, cert: &CertificateDer<'_>, between: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        let e = match self.usual.verify_server_cert(cert, between, name, ocsp, now) {
            Ok(v) => return Ok(v),
            Err(e) => e,
        };
        // Anything but the certificate being at fault is no question of trust; and one that was
        // withdrawn is known to be in the wrong hands.
        if !matches!(&e, rustls::Error::InvalidCertificate(c) if *c != CertificateError::Revoked) {
            return Err(e);
        }
        let host = host_key(&name.to_str());
        let sha256: String = Sha256::digest(cert).iter().map(|b| format!("{b:02x}")).collect();
        let mine = self.allowed.iter().find(|a| a.host == host);
        if mine.is_some_and(|a| a.sha256 == sha256) {
            return Ok(ServerCertVerified::assertion());
        }
        if let Some(r) = &self.refused {
            let why = trouble::certificate(&e).unwrap_or("is not right").to_string();
            *r.lock().unwrap() = Some(RefusedCertificate { host, sha256, why, changed: mine.is_some() });
        }
        Err(if mine.is_some() { rustls::Error::InvalidCertificate(CertificateError::Other(OtherError(Arc::new(Changed)))) } else { e })
    }

    // Whoever answers must hold the certificate's key, whichever certificate it is.
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.usual.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.usual.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.usual.supported_verify_schemes()
    }
}

/// TLS as the HTTP library sets it up, but for `allowed`.
pub(crate) fn tls(allowed: &[AllowedCertificate], refused: Option<Arc<Mutex<Option<RefusedCertificate>>>>) -> Result<rustls::ClientConfig> {
    let usual = WebPkiServerVerifier::builder_with_provider(Arc::new(roots()), provider()).build().context("TLS is not available")?;
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .context("TLS is not available")?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned { usual, allowed: allowed.to_vec(), refused }))
        .with_no_client_auth();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(cfg)
}

impl Manager {
    /// The certificate that makes `url` fail, for the user to look at and allow. Nothing is asked of
    /// the server that has it.
    pub async fn refused_certificate(&self, url: &str) -> Result<RefusedCertificate> {
        let u = url::Url::parse(url.trim()).context("invalid URL")?;
        if crate::ftp::is_ftp(url) {
            return self.refused_by_ftp(url).await;
        }
        if !matches!(u.scheme(), "http" | "https") {
            bail!("only a web or FTP server's certificate can be looked at (https, ftps)");
        }
        let (s, refused) = (self.settings(), Arc::new(Mutex::new(None)));
        let http = crate::http_builder(&s)?.use_preconfigured_tls(tls(&s.allowed_certificates, Some(refused.clone()))?).build()?;
        let r = Self::answer(url.trim(), s.connect_timeout(), async { http.get(u).header(reqwest::header::RANGE, "bytes=0-0").send().await.map_err(|e| trouble::Trouble::broken(url.trim(), e)) }).await;
        let found = refused.lock().unwrap().take();
        match (found, r) {
            (Some(c), _) => Ok(c),
            (None, Ok(_)) => bail!("nothing is wrong with the server's certificate"),
            (None, Err(e)) => Err(anyhow!(trouble::explain(&e.into(), false, &s.proxy))),
        }
    }
}

/// Fill `b` with bytes nobody can guess.
pub(crate) fn random(b: &mut [u8]) -> Result<()> {
    provider().secure_random.fill(b).map_err(|e| anyhow::anyhow!("no random numbers: {e:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &[u8] = include_bytes!("../tests/common/tls/self-one.crt.der");
    const TWO: &[u8] = include_bytes!("../tests/common/tls/self-two.crt.der");

    fn entry(host: &str, cert: &[u8]) -> AllowedCertificate {
        AllowedCertificate { host: host.into(), sha256: Sha256::digest(cert).iter().map(|b| format!("{b:02x}")).collect(), added: 1 }
    }

    #[test]
    fn a_certificate_is_allowed_for_its_server_alone_and_no_other_for_that_server() {
        let usual = WebPkiServerVerifier::builder_with_provider(Arc::new(roots()), provider()).build().unwrap();
        let v = Pinned { usual, allowed: vec![entry("nas.example", ONE), entry("10.0.0.9", ONE)], refused: None };
        let ask = |cert: &'static [u8], name: &str, year: u64| v.verify_server_cert(&CertificateDer::from(cert), &[], &ServerName::try_from(name.to_string()).unwrap(), &[], UnixTime::since_unix_epoch(std::time::Duration::from_secs((year - 1970) * 31_557_600)));
        assert!(ask(ONE, "nas.example", 2027).is_ok() && ask(ONE, "NAS.example", 2027).is_ok() && ask(ONE, "10.0.0.9", 2027).is_ok());
        assert!(ask(ONE, "nas.example", 2300).is_ok(), "expired since: it is the same one");
        for (cert, name) in [(ONE, "other.example"), (ONE, "sub.nas.example"), (ONE, "10.0.0.8"), (TWO, "nas.example")] {
            assert!(ask(cert, name, 2027).is_err(), "{name}");
        }
        let changed = |r: Result<ServerCertVerified, rustls::Error>| trouble::certificate(&r.unwrap_err()).unwrap().contains("not the one you allowed");
        assert!(changed(ask(TWO, "nas.example", 2027)) && !changed(ask(TWO, "other.example", 2027)));
    }

    #[test]
    fn a_list_names_servers_and_fingerprints_and_nothing_wider() {
        let mut l = vec![AllowedCertificate { host: " NAS.lan ".into(), sha256: "AB:".repeat(31) + "ab", added: 0 }, entry("[fd00::1]", ONE)];
        validate(&mut l).unwrap();
        assert_eq!((l[0].host.as_str(), l[0].sha256.as_str(), l[1].host.as_str()), ("nas.lan", "ab".repeat(32).as_str(), "fd00::1"));
        assert!(l[0].added > 0);
        for host in ["", "*", "*.lan", "https://nas.lan", "nas.lan:443", "a b"] {
            assert!(validate(&mut [entry(host, ONE)]).is_err(), "{host:?}");
        }
        assert!(validate(&mut [AllowedCertificate { sha256: "ab".into(), ..entry("a.b", ONE) }]).is_err());
        assert!(validate(&mut [entry("a.b", ONE), entry("A.b", TWO)]).is_err());
    }
}
