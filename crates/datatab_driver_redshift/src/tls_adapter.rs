//! TLS setup for the Redshift driver: rustls verifiers, root CA loading
//! (every certificate of a bundle is trusted), the pinned-certificate path,
//! and the `postgres`-to-`rustls` stream adapter.
//!
//! `verify-ca` and `verify-full` use webpki exactly as rustls does, with one
//! addition: a server certificate whose DER bytes equal a certificate in the
//! user's root CA file is accepted as pinned. That keeps the common
//! `openssl req -x509` self-signed setup working even though webpki refuses
//! CA:TRUE end entities, X.509 v1 certificates and certificates without a SAN.

use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::io::BufReader;
use std::net::Ipv6Addr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use datatab_core::DbError;
use postgres::tls::{ChannelBinding, MakeTlsConnect, TlsConnect, TlsStream as PgTlsStream};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use sha2::{Digest, Sha256, Sha384, Sha512};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_rustls::TlsConnector;
use x509_parser::extensions::GeneralName;
use x509_parser::oid_registry::{
    OID_PKCS1_MD5WITHRSAENC, OID_PKCS1_SHA1WITHRSA, OID_PKCS1_SHA256WITHRSA,
    OID_PKCS1_SHA384WITHRSA, OID_PKCS1_SHA512WITHRSA, OID_SHA1_WITH_RSA, OID_SIG_DSA_WITH_SHA1,
    OID_SIG_ECDSA_WITH_SHA256, OID_SIG_ECDSA_WITH_SHA384, OID_SIG_ECDSA_WITH_SHA512,
};
use x509_parser::prelude::{X509Certificate, parse_x509_certificate};

/// Optional TLS certificate material resolved from a connection profile.
///
/// `root_cert_path` adds a private certificate authority to the system trust
/// store; `client_cert_path` + `client_key_path` supply a PEM certificate/key
/// pair for mutual TLS. All three are independent paths on disk, loaded when a
/// TLS-enabled connection is opened. The root CA loads only when the mode
/// validates the chain.
#[derive(Debug, Default, Clone)]
pub(crate) struct RedshiftTlsCerts {
    pub(crate) root_cert_path: Option<String>,
    pub(crate) client_cert_path: Option<String>,
    pub(crate) client_key_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TlsVerification {
    pub(crate) chain: bool,
    pub(crate) hostname: bool,
}

/// The validation policy a parsed `sslmode` selects. The verify modes cannot
/// reach the no-verification verifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Policy {
    InsecureNoVerify,
    VerifyCa,
    VerifyFull,
}

impl TlsVerification {
    fn policy(self) -> Policy {
        match (self.chain, self.hostname) {
            (true, true) => Policy::VerifyFull,
            (true, false) => Policy::VerifyCa,
            (false, _) => Policy::InsecureNoVerify,
        }
    }
}

/// Builds the rustls configuration for one connection.
///
/// The root CA file is read only in the verify modes and is *added* to the
/// operating system's roots, as the native TLS connector did. The verify
/// modes fail before dialing when the file is missing or holds no certificate;
/// the modes that check no certificate ignore a stale path.
pub(crate) fn build_client_config(
    verification: TlsVerification,
    certs: &RedshiftTlsCerts,
    direct: bool,
) -> Result<Arc<ClientConfig>, DbError> {
    let policy = verification.policy();
    let provider = CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()));

    let (roots, pinned) = if policy != Policy::InsecureNoVerify {
        let pinned = match certs.root_cert_path.as_deref() {
            Some(path) => load_root_certificates(path)?,
            None => Vec::new(),
        };
        let roots = load_roots(&pinned, certs.root_cert_path.as_deref())?;
        (roots, pinned)
    } else {
        (RootCertStore::empty(), Vec::new())
    };

    if policy != Policy::InsecureNoVerify && roots.is_empty() && pinned.is_empty() {
        return Err(DbError::ConnectionFailed(
            "TLS certificate verification is enabled but no CA certificate is available; set a root CA certificate file".into(),
        ));
    }

    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(tls_setup_error)?;

    let builder = match policy {
        Policy::InsecureNoVerify => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoCertVerifier { provider })),
        Policy::VerifyCa | Policy::VerifyFull => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(RedshiftServerVerifier {
                provider,
                policy,
                roots: Arc::new(roots),
                pinned,
            })),
    };

    let builder = match load_client_identity(certs)? {
        Some((chain, key)) => builder
            .with_client_auth_cert(chain, key)
            .map_err(|error| client_auth_error(certs.client_cert_path.as_deref(), error))?,
        None => builder.with_no_client_auth(),
    };

    let mut config = builder;
    if direct {
        config.alpn_protocols = vec![b"postgresql".to_vec()];
    }
    Ok(Arc::new(config))
}

fn tls_setup_error(error: impl std::fmt::Display) -> DbError {
    DbError::ConnectionFailed(format!("TLS setup failed: {error}").into())
}

fn client_auth_error(path: Option<&str>, error: rustls::Error) -> DbError {
    let path = path.unwrap_or("(client certificate)");
    if matches!(
        error,
        rustls::Error::InconsistentKeys(rustls::InconsistentKeys::KeyMismatch)
    ) {
        return DbError::ConnectionFailed(
            format!(
                "Invalid TLS client certificate '{path}' or its private key: the private key does not match the certificate"
            )
            .into(),
        );
    }
    DbError::ConnectionFailed(
        format!("Invalid TLS client certificate '{path}' or its private key: {error}").into(),
    )
}

/// Loads the operating system roots and adds the user's CA certificates.
fn load_roots(
    user_certificates: &[CertificateDer<'static>],
    root_cert_path: Option<&str>,
) -> Result<RootCertStore, DbError> {
    let mut roots = RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    for error in &native.errors {
        log::warn!("Redshift TLS: a platform root could not be read: {error}");
    }
    let (added, ignored) = roots.add_parsable_certificates(native.certs);
    if ignored > 0 {
        log::warn!(
            "Redshift TLS: ignored {ignored} platform root certificate(s) rustls could not parse"
        );
    }
    if added == 0 && native.errors.is_empty() {
        log::warn!("Redshift TLS: the platform returned no usable root certificate");
    }

    if let Some(path) = root_cert_path {
        for certificate in user_certificates {
            let Ok((remainder, parsed)) = parse_x509_certificate(certificate.as_ref()) else {
                return Err(DbError::ConnectionFailed(
                    format!(
                        "Invalid TLS root certificate '{path}': malformed PEM or X.509 certificate"
                    )
                    .into(),
                ));
            };
            if !remainder.is_empty() {
                return Err(DbError::ConnectionFailed(
                    format!(
                        "Invalid TLS root certificate '{path}': malformed PEM or X.509 certificate"
                    )
                    .into(),
                ));
            }
            if !is_user_trust_anchor(&parsed) {
                continue;
            }
            roots.add(certificate.clone()).map_err(|error| {
                DbError::ConnectionFailed(
                    format!("Invalid TLS root certificate '{path}': {error}").into(),
                )
            })?;
        }
    }

    Ok(roots)
}

/// A user certificate becomes a webpki trust anchor only when it is a CA
/// certificate, or an X.509 v1 certificate that is self-signed. A v3 end
/// entity (CA:FALSE) stays only in the pinned set, where it can vouch for
/// nothing but its own exact bytes.
pub(crate) fn is_user_trust_anchor(certificate: &X509Certificate<'_>) -> bool {
    if certificate.version() == x509_parser::x509::X509Version::V1 {
        certificate.issuer() == certificate.subject()
    } else {
        certificate.is_ca()
    }
}

/// Reads and parses every certificate block of a root CA file.
///
/// The file is first split into certificate blocks by [`certificate_blocks`],
/// which accepts CR, LF and CRLF line endings, comments and non-RFC-7468
/// banners around the markers, and the old `X509 CERTIFICATE` label. Each
/// well-formed block then goes through the rustls PEM reader, so every
/// certificate of a bundle is trusted and a damaged block rejects the file.
pub(crate) fn load_root_certificates(path: &str) -> Result<Vec<CertificateDer<'static>>, DbError> {
    let pem = std::fs::read(path).map_err(|error| {
        DbError::ConnectionFailed(
            format!("Failed to read TLS root certificate '{path}': {error}").into(),
        )
    })?;

    let blocks = certificate_blocks(&pem).map_err(|reason| {
        DbError::ConnectionFailed(format!("Invalid TLS root certificate '{path}': {reason}").into())
    })?;

    if blocks.is_empty() {
        return Err(DbError::ConnectionFailed(
            format!("Invalid TLS root certificate '{path}': no PEM certificates found").into(),
        ));
    }

    let mut certificates = Vec::with_capacity(blocks.len());
    for block in blocks {
        let mut reader = BufReader::new(block.as_slice());
        let mut parsed = 0;
        for certificate in rustls_pemfile::certs(&mut reader) {
            let certificate = certificate.map_err(|_| {
                DbError::ConnectionFailed(
                    format!(
                        "Invalid TLS root certificate '{path}': malformed PEM or X.509 certificate"
                    )
                    .into(),
                )
            })?;
            let Ok((remainder, _)) = parse_x509_certificate(certificate.as_ref()) else {
                return Err(DbError::ConnectionFailed(
                    format!(
                        "Invalid TLS root certificate '{path}': malformed PEM or X.509 certificate"
                    )
                    .into(),
                ));
            };
            if !remainder.is_empty() {
                return Err(DbError::ConnectionFailed(
                    format!(
                        "Invalid TLS root certificate '{path}': malformed PEM or X.509 certificate"
                    )
                    .into(),
                ));
            }
            certificates.push(certificate);
            parsed += 1;
        }
        if parsed == 0 {
            return Err(DbError::ConnectionFailed(
                format!(
                    "Invalid TLS root certificate '{path}': malformed PEM or X.509 certificate"
                )
                .into(),
            ));
        }
    }

    Ok(certificates)
}

/// Splits a PEM file into the certificate blocks it well-formed-ly contains.
///
/// The returned blocks are rebuilt with LF line endings and clean markers, so
/// the strict rustls PEM reader accepts them. Text outside a block is
/// ignored. `CERTIFICATE` and the old `X509 CERTIFICATE` label count;
/// `TRUSTED CERTIFICATE`, private keys and every other block are skipped, as
/// the native reader did. A damaged certificate block is an error rather than
/// a partial load.
fn certificate_blocks(pem: &[u8]) -> Result<Vec<Vec<u8>>, &'static str> {
    let pem = pem.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(pem);
    let text = String::from_utf8_lossy(pem);

    let mut blocks: Vec<Vec<u8>> = Vec::new();
    let mut current: Option<(String, Vec<String>)> = None;

    for line in text.split(['\n', '\r']) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        if line.starts_with("-----BEGIN ") {
            let label = marker_label(line, "-----BEGIN ");
            let is_certificate = line.starts_with("-----BEGIN CERTIFICATE")
                || line.starts_with("-----BEGIN X509 CERTIFICATE");
            match label {
                Some(label) => {
                    if current.is_some() {
                        return Err("malformed PEM or X.509 certificate");
                    }
                    if is_certificate_label(&label) {
                        current = Some((label, Vec::new()));
                    }
                }
                None if current.is_some() || is_certificate => {
                    return Err("malformed PEM or X.509 certificate");
                }
                None => {}
            }
            continue;
        }

        if line.starts_with("-----END ") {
            let Some((open_label, body)) = current.take() else {
                continue;
            };
            let Some(label) = marker_label(line, "-----END ") else {
                return Err("malformed PEM or X.509 certificate");
            };
            if label != open_label {
                return Err("malformed PEM or X.509 certificate");
            }
            if is_certificate_label(&open_label) {
                blocks.push(rebuild_block(&open_label, &body));
            }
            continue;
        }

        if let Some((_, body)) = current.as_mut() {
            body.push(line.to_string());
        }
    }

    if current.is_some() {
        return Err("malformed PEM or X.509 certificate");
    }

    Ok(blocks)
}

fn is_certificate_label(label: &str) -> bool {
    label == "CERTIFICATE" || label == "X509 CERTIFICATE"
}

/// Returns the label of a marker line, tolerating indentation, trailing
/// whitespace and a trailing comment after the closing five hyphens.
fn marker_label(line: &str, marker: &str) -> Option<String> {
    let rest = line.trim().strip_prefix(marker)?;
    let end = rest.find("-----")?;
    let label = rest[..end].trim();
    if label.is_empty() || label.contains("-----") {
        return None;
    }
    Some(label.to_string())
}

fn rebuild_block(_label: &str, body: &[String]) -> Vec<u8> {
    // The rustls PEM reader does not read the legacy label; its DER is the
    // same certificate, so every accepted block is rewritten canonically.
    let mut block = Vec::new();
    block.extend_from_slice(b"-----BEGIN CERTIFICATE-----\n");
    for line in body {
        block.extend_from_slice(line.as_bytes());
        block.push(b'\n');
    }
    block.extend_from_slice(b"-----END CERTIFICATE-----\n");
    block
}

/// Reads the client certificate chain and private key for mutual TLS.
///
/// `None` means an ordinary server-authenticated connection. One path without
/// the other is refused before dialing; key material never appears in an
/// error message.
pub(crate) fn load_client_identity(
    certs: &RedshiftTlsCerts,
) -> Result<Option<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)>, DbError> {
    match (
        certs.client_cert_path.as_deref(),
        certs.client_key_path.as_deref(),
    ) {
        (None, None) => Ok(None),
        (Some(cert_path), Some(key_path)) => {
            let cert_pem = read_client_file(cert_path, "certificate")?;
            let key_pem = read_client_file(key_path, "key")?;
            let chain = load_client_certificate_chain(cert_path, &cert_pem)?;

            let key_pem = key_pem.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&key_pem);
            let mut reader = BufReader::new(key_pem);
            let key = rustls_pemfile::private_key(&mut reader).map_err(|_| {
                DbError::ConnectionFailed(
                    format!(
                        "Invalid TLS client key '{key_path}': malformed or unsupported private key"
                    )
                    .into(),
                )
            })?;
            let key = key.ok_or_else(|| {
                DbError::ConnectionFailed(
                    format!("Invalid TLS client key '{key_path}': no PEM private key found").into(),
                )
            })?;

            Ok(Some((chain, key)))
        }
        (Some(cert_path), None) => Err(DbError::ConnectionFailed(
            format!("TLS client certificate '{cert_path}' provided without a matching private key")
                .into(),
        )),
        (None, Some(key_path)) => Err(DbError::ConnectionFailed(
            format!("TLS client private key '{key_path}' provided without a matching certificate")
                .into(),
        )),
    }
}

/// Reads the client certificate chain with the same PEM framing as a root
/// CA file: comments, banners, CR/CRLF line endings, the legacy
/// `X509 CERTIFICATE` label and a key in the same file are accepted, and every
/// certificate block stays in file order.
fn load_client_certificate_chain(
    cert_path: &str,
    cert_pem: &[u8],
) -> Result<Vec<CertificateDer<'static>>, DbError> {
    let malformed = || {
        DbError::ConnectionFailed(
            format!("Invalid TLS client certificate '{cert_path}': malformed PEM certificate")
                .into(),
        )
    };
    let blocks = certificate_blocks(cert_pem).map_err(|_| malformed())?;
    if blocks.is_empty() {
        return Err(DbError::ConnectionFailed(
            format!("Invalid TLS client certificate '{cert_path}': no PEM certificates found")
                .into(),
        ));
    }

    let mut chain = Vec::new();
    for block in blocks {
        let mut reader = BufReader::new(block.as_slice());
        for certificate in rustls_pemfile::certs(&mut reader) {
            let certificate = certificate.map_err(|_| malformed())?;
            let Ok((remainder, _)) = parse_x509_certificate(certificate.as_ref()) else {
                return Err(malformed());
            };
            if !remainder.is_empty() {
                return Err(malformed());
            }
            chain.push(certificate);
        }
    }
    if chain.is_empty() {
        return Err(DbError::ConnectionFailed(
            format!("Invalid TLS client certificate '{cert_path}': no PEM certificates found")
                .into(),
        ));
    }
    Ok(chain)
}

fn read_client_file(path: &str, kind: &str) -> Result<Vec<u8>, DbError> {
    std::fs::read(path).map_err(|error| {
        DbError::ConnectionFailed(
            format!("Failed to read TLS client {kind} '{path}': {error}").into(),
        )
    })
}

/// `require` and `prefer`: encryption with no certificate validation.
#[derive(Debug)]
struct NoCertVerifier {
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for NoCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _certificate: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _certificate: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// The verifier for `verify-ca` and `verify-full`.
///
/// Everything that is not a pinned certificate takes rustls's normal webpki
/// path. A pinned certificate is one whose DER bytes equal a certificate in
/// the user's own CA file; only that exact certificate is accepted, and only
/// in these two modes.
#[derive(Debug)]
pub(crate) struct RedshiftServerVerifier {
    pub(crate) provider: Arc<CryptoProvider>,
    pub(crate) policy: Policy,
    pub(crate) roots: Arc<RootCertStore>,
    pub(crate) pinned: Vec<CertificateDer<'static>>,
}

impl RedshiftServerVerifier {
    fn pinned_certificate<'a>(
        &'a self,
        end_entity: &CertificateDer<'_>,
    ) -> Option<X509Certificate<'a>> {
        self.pinned
            .iter()
            .find(|pinned| pinned.as_ref() == end_entity.as_ref())
            .and_then(|pinned| parse_x509_certificate(pinned.as_ref()).ok())
            .map(|(_, certificate)| certificate)
    }

    fn verify_pinned(
        &self,
        certificate: &X509Certificate<'_>,
        server_name: &ServerName<'_>,
        now: UnixTime,
    ) -> Result<(), rustls::Error> {
        let now = x509_parser::time::ASN1Time::from_timestamp(now.as_secs() as i64)
            .map_err(|_| rustls::Error::FailedToGetCurrentTime)?;
        let validity = certificate.validity();
        if now < validity.not_before {
            return Err(CertificateError::NotValidYet.into());
        }
        if now > validity.not_after {
            return Err(CertificateError::Expired.into());
        }
        if self.policy == Policy::VerifyFull && !pinned_name_matches(certificate, server_name) {
            return Err(CertificateError::NotValidForName.into());
        }
        Ok(())
    }

    /// webpki cannot parse an X.509 v1 end entity at all, so a pinned v1
    /// certificate needs the handshake signature checked here. The check is
    /// never skipped: an unsupported key or scheme fails the handshake.
    fn is_pinned_v1(&self, certificate: &CertificateDer<'_>) -> bool {
        self.pinned_certificate(certificate)
            .is_some_and(|certificate| certificate.version() == x509_parser::x509::X509Version::V1)
    }
}

impl ServerCertVerifier for RedshiftServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if let Some(certificate) = self.pinned_certificate(end_entity) {
            self.verify_pinned(&certificate, server_name, now)?;
            return Ok(ServerCertVerified::assertion());
        }

        let certificate = rustls::server::ParsedCertificate::try_from(end_entity)?;
        rustls::client::verify_server_cert_signed_by_trust_anchor(
            &certificate,
            &self.roots,
            intermediates,
            now,
            self.provider.signature_verification_algorithms.all,
        )?;
        if self.policy == Policy::VerifyFull {
            rustls::client::verify_server_name(&certificate, server_name)?;
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        if self.is_pinned_v1(certificate) {
            return verify_pinned_signature(
                message,
                certificate,
                signature,
                &self.provider.signature_verification_algorithms,
                false,
            );
        }
        verify_tls12_signature(
            message,
            certificate,
            signature,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        if self.is_pinned_v1(certificate) {
            return verify_pinned_signature(
                message,
                certificate,
                signature,
                &self.provider.signature_verification_algorithms,
                true,
            );
        }
        verify_tls13_signature(
            message,
            certificate,
            signature,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Verifies the TLS handshake signature for a pinned certificate.
///
/// webpki cannot parse an X.509 v1 end entity, so the certificate's
/// `subjectPublicKey` is taken out with the X.509 parser and handed to the
/// rustls crypto provider's own `SignatureVerificationAlgorithm`
/// implementations. The schemes and their order come from the provider's
/// `WebPkiSupportedAlgorithms` mapping, exactly as rustls uses it for TLS 1.2
/// and 1.3; no cryptographic primitive is implemented here.
fn verify_pinned_signature(
    message: &[u8],
    certificate: &CertificateDer<'_>,
    signature: &DigitallySignedStruct,
    supported: &rustls::crypto::WebPkiSupportedAlgorithms,
    tls13: bool,
) -> Result<HandshakeSignatureValid, rustls::Error> {
    if tls13 && !tls13_scheme_allowed(signature.scheme) {
        return Err(rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme.into());
    }

    let (_, certificate) = parse_x509_certificate(certificate.as_ref())
        .map_err(|_| rustls::Error::InvalidCertificate(CertificateError::BadEncoding))?;
    let spki = certificate.public_key();
    let Some(public_key) = pinned_public_key(spki) else {
        return Err(CertificateError::BadEncoding.into());
    };
    let Some(algorithm_id) = spki_algorithm_id(spki) else {
        return Err(CertificateError::BadEncoding.into());
    };

    let Some(candidates) = supported
        .mapping
        .iter()
        .find(|(scheme, _)| *scheme == signature.scheme)
        .map(|(_, algorithms)| *algorithms)
    else {
        return Err(rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme.into());
    };

    if tls13 {
        let Some(algorithm) = candidates.first() else {
            return Err(rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme.into());
        };
        return verify_with_provider_algorithm(
            *algorithm,
            &algorithm_id,
            public_key,
            message,
            signature,
        );
    }

    for algorithm in candidates {
        if algorithm.public_key_alg_id().as_ref() == algorithm_id.as_slice() {
            return verify_with_provider_algorithm(
                *algorithm,
                &algorithm_id,
                public_key,
                message,
                signature,
            );
        }
    }

    Err(CertificateError::BadSignature.into())
}

fn verify_with_provider_algorithm(
    algorithm: &dyn rustls::pki_types::SignatureVerificationAlgorithm,
    algorithm_id: &[u8],
    public_key: &[u8],
    message: &[u8],
    signature: &DigitallySignedStruct,
) -> Result<HandshakeSignatureValid, rustls::Error> {
    if algorithm.public_key_alg_id().as_ref() != algorithm_id {
        return Err(CertificateError::BadSignature.into());
    }
    algorithm
        .verify_signature(public_key, message, signature.signature())
        .map_err(|_| CertificateError::BadSignature.into())
        .map(|()| HandshakeSignatureValid::assertion())
}

/// The pinned certificate's `subjectPublicKey`, refusing a BIT STRING whose
/// unused-bits count is not zero.
pub(crate) fn pinned_public_key<'a>(
    spki: &'a x509_parser::x509::SubjectPublicKeyInfo<'_>,
) -> Option<&'a [u8]> {
    if spki.subject_public_key.unused_bits != 0 {
        return None;
    }
    Some(spki.subject_public_key.data.as_ref())
}

/// Re-encodes the certificate's `AlgorithmIdentifier` in the form the rustls
/// provider compares: the algorithm OID and its parameters, without the outer
/// `SEQUENCE`.
fn spki_algorithm_id(spki: &x509_parser::x509::SubjectPublicKeyInfo<'_>) -> Option<Vec<u8>> {
    use x509_parser::asn1_rs::ToDer;

    let mut algorithm_id = spki.algorithm.algorithm.to_der_vec().ok()?;
    if let Some(parameters) = &spki.algorithm.parameters {
        algorithm_id.extend_from_slice(&parameters.to_der_vec().ok()?);
    }
    Some(algorithm_id)
}

/// The TLS 1.3 scheme rules rustls applies before choosing a verifier:
/// RSA PKCS#1, SHA-1, DSA and unknown legacy schemes are not allowed.
fn tls13_scheme_allowed(scheme: SignatureScheme) -> bool {
    matches!(
        scheme,
        SignatureScheme::RSA_PSS_SHA256
            | SignatureScheme::RSA_PSS_SHA384
            | SignatureScheme::RSA_PSS_SHA512
            | SignatureScheme::ECDSA_NISTP256_SHA256
            | SignatureScheme::ECDSA_NISTP384_SHA384
            | SignatureScheme::ECDSA_NISTP521_SHA512
            | SignatureScheme::ED25519
            | SignatureScheme::ED448
            | SignatureScheme::ML_DSA_44
            | SignatureScheme::ML_DSA_65
            | SignatureScheme::ML_DSA_87
    )
}

/// `verify-full` name matching for a pinned certificate: SAN DNS/IP entries
/// when present, otherwise the subject CN. `*.` covers exactly one label; an
/// IP host must equal the CN text exactly.
fn pinned_name_matches(certificate: &X509Certificate<'_>, server_name: &ServerName<'_>) -> bool {
    let Ok(names) = certificate.subject_alternative_name() else {
        return false;
    };

    let mut has_dns_or_ip = false;
    for name in names.iter().flat_map(|names| &names.value.general_names) {
        match name {
            GeneralName::DNSName(certificate_name) => {
                has_dns_or_ip = true;
                if let ServerName::DnsName(host) = server_name
                    && dns_name_matches(certificate_name, host.as_ref())
                {
                    return true;
                }
            }
            GeneralName::IPAddress(address) => {
                has_dns_or_ip = true;
                if let ServerName::IpAddress(host) = server_name
                    && ip_address_matches(address, (*host).into())
                {
                    return true;
                }
            }
            _ => {}
        }
    }

    if has_dns_or_ip {
        return false;
    }

    certificate
        .subject()
        .iter_common_name()
        .filter_map(|attribute| attribute.as_str().ok())
        .any(|common_name| common_name_matches(common_name, server_name))
}

fn common_name_matches(common_name: &str, server_name: &ServerName<'_>) -> bool {
    match server_name {
        ServerName::DnsName(host) => dns_name_matches(common_name, host.as_ref()),
        ServerName::IpAddress(host) => {
            common_name.eq_ignore_ascii_case(&std::net::IpAddr::from(*host).to_string())
        }
        _ => false,
    }
}

pub(crate) fn dns_name_matches(pattern: &str, host: &str) -> bool {
    if pattern.is_empty()
        || pattern.starts_with('.')
        || pattern.ends_with('.')
        || pattern.contains("..")
        || pattern.contains('\0')
    {
        return false;
    }

    let host = host.strip_suffix('.').unwrap_or(host);
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || host.contains('\0')
    {
        return false;
    }

    let pattern = pattern.to_ascii_lowercase();
    let host = host.to_ascii_lowercase();

    if let Some(suffix) = pattern.strip_prefix("*.") {
        if suffix.is_empty() || suffix.contains('*') || !suffix.contains('.') {
            return false;
        }
        let Some(prefix) = host.strip_suffix(suffix) else {
            return false;
        };
        let Some(label) = prefix.strip_suffix('.') else {
            return false;
        };
        return !label.is_empty() && !label.contains('.');
    }

    !pattern.contains('*') && pattern == host
}

fn ip_address_matches(certificate_address: &[u8], host: std::net::IpAddr) -> bool {
    match host {
        std::net::IpAddr::V4(address) => certificate_address == address.octets(),
        std::net::IpAddr::V6(address) => certificate_address == address.octets(),
    }
}

/// Builds a fresh `TlsConnect` for each connection or cancel request.
#[derive(Clone)]
pub(crate) struct MakeRustlsConnect {
    config: Arc<ClientConfig>,
}

impl MakeRustlsConnect {
    pub(crate) fn new(config: Arc<ClientConfig>) -> Self {
        Self { config }
    }
}

/// One connection's host name, captured before the TLS handshake.
pub(crate) struct RustlsConnect {
    config: Arc<ClientConfig>,
    domain: String,
}

impl<S> MakeTlsConnect<S> for MakeRustlsConnect
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    type Stream = RustlsStream<S>;
    type TlsConnect = RustlsConnect;
    type Error = Infallible;

    fn make_tls_connect(&mut self, domain: &str) -> Result<Self::TlsConnect, Self::Error> {
        Ok(RustlsConnect {
            config: self.config.clone(),
            domain: domain.to_string(),
        })
    }
}

impl<S> TlsConnect<S> for RustlsConnect
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    type Stream = RustlsStream<S>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Stream, Self::Error>> + Send>>;

    fn connect(self, stream: S) -> Self::Future {
        Box::pin(async move {
            let server_name = parse_server_name(&self.domain)?;
            let connector = TlsConnector::from(self.config);
            let stream = connector
                .connect(server_name, stream)
                .await
                .map_err(io::Error::other)?;
            Ok(RustlsStream { inner: stream })
        })
    }
}

/// A rustls client stream with the channel binding the PostgreSQL protocol
/// asks for.
pub(crate) struct RustlsStream<S> {
    inner: tokio_rustls::client::TlsStream<S>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for RustlsStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for RustlsStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> PgTlsStream for RustlsStream<S> {
    fn channel_binding(&self) -> ChannelBinding {
        let Some(certificate) = self
            .inner
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|certificates| certificates.first())
        else {
            return ChannelBinding::none();
        };

        match tls_server_end_point(certificate.as_ref()) {
            Some(digest) => ChannelBinding::tls_server_end_point(digest),
            None => ChannelBinding::none(),
        }
    }
}

/// Parses the host name the protocol gave us. IPv6 literals may carry a zone
/// suffix and may arrive in brackets; neither is part of a rustls name.
fn parse_server_name(domain: &str) -> Result<ServerName<'static>, io::Error> {
    let host = domain
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(domain);

    let host = match host.rsplit_once('%') {
        Some((address, _zone)) if address.parse::<Ipv6Addr>().is_ok() => address,
        _ => host,
    };

    if host.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no hostname provided for TLS handshake",
        ));
    }

    ServerName::try_from(host.to_string())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

/// RFC 5929 `tls-server-end-point`: hash the leaf certificate with the hash
/// used by its signature algorithm, or SHA-256 for MD5/SHA-1.
fn tls_server_end_point(certificate: &[u8]) -> Option<Vec<u8>> {
    let (_, certificate) = parse_x509_certificate(certificate).ok()?;
    let algorithm = &certificate.signature_algorithm.algorithm;

    if algorithm == &OID_PKCS1_SHA384WITHRSA || algorithm == &OID_SIG_ECDSA_WITH_SHA384 {
        return Some(Sha384::digest(certificate.as_ref()).to_vec());
    }
    if algorithm == &OID_PKCS1_SHA512WITHRSA || algorithm == &OID_SIG_ECDSA_WITH_SHA512 {
        return Some(Sha512::digest(certificate.as_ref()).to_vec());
    }
    if algorithm == &OID_PKCS1_SHA256WITHRSA
        || algorithm == &OID_SIG_ECDSA_WITH_SHA256
        || algorithm == &OID_PKCS1_SHA1WITHRSA
        || algorithm.as_bytes() == [0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x01]
        || algorithm == &OID_SIG_DSA_WITH_SHA1
        || algorithm == &OID_SHA1_WITH_RSA
        || algorithm == &OID_PKCS1_MD5WITHRSAENC
    {
        return Some(Sha256::digest(certificate.as_ref()).to_vec());
    }

    None
}

#[cfg(test)]
mod tests {
    use super::{MakeRustlsConnect, parse_server_name};
    use rustls::pki_types::ServerName;

    #[test]
    fn a_dns_name_becomes_a_dns_server_name() {
        assert!(matches!(
            parse_server_name("db.example.com"),
            Ok(ServerName::DnsName(_))
        ));
    }

    #[test]
    fn an_empty_host_is_an_input_error() {
        assert!(parse_server_name("").is_err());
    }

    #[test]
    fn make_tls_connect_accepts_an_empty_domain_until_the_socket_is_known() {
        let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = std::sync::Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("protocol versions")
                .with_root_certificates(rustls::RootCertStore::empty())
                .with_no_client_auth(),
        );
        let mut connector = MakeRustlsConnect::new(config);

        let result = <MakeRustlsConnect as postgres::tls::MakeTlsConnect<postgres::Socket>>::make_tls_connect(
            &mut connector,
            "",
        );

        assert!(
            result.is_ok(),
            "an empty domain must not fail before SSLRequest"
        );
    }
    #[test]
    fn tls13_rejects_rsa_pkcs1_and_sha1_schemes() {
        use rustls::SignatureScheme;

        for scheme in [
            SignatureScheme::RSA_PKCS1_SHA1,
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
        ] {
            assert!(!super::tls13_scheme_allowed(scheme), "{scheme:?}");
        }
        for scheme in [
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ED25519,
        ] {
            assert!(super::tls13_scheme_allowed(scheme), "{scheme:?}");
        }
    }
    #[test]
    fn a_public_key_with_unused_bits_is_refused() {
        use std::borrow::Cow;
        use x509_parser::asn1_rs::{BitString, Oid};
        use x509_parser::x509::{AlgorithmIdentifier, SubjectPublicKeyInfo};

        let oid = Oid::from(&[1, 2, 840, 113549, 1, 1, 1]).expect("rsaEncryption OID");
        let spki = SubjectPublicKeyInfo {
            algorithm: AlgorithmIdentifier::new(oid, None),
            subject_public_key: BitString {
                unused_bits: 1,
                data: Cow::Borrowed(&[0x01]),
            },
            raw: &[],
        };

        assert!(super::pinned_public_key(&spki).is_none());
    }
}
