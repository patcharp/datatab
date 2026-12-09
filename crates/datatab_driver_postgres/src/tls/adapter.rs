//! The `postgres`-to-`rustls` bridge.
//!
//! `postgres` speaks the same TLS traits as `tokio-postgres`, so this adapter
//! only has to remember the host name until the server has accepted the
//! `SSLRequest`, build a rustls `ServerName`, and wrap the socket. Parsing the
//! name here rather than in `make_tls_connect` keeps Unix-socket and
//! `hostaddr`-only `prefer` connections working: those never reach `connect`.

#![forbid(unsafe_code)]

use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::net::Ipv6Addr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use postgres::tls::{ChannelBinding, MakeTlsConnect, TlsConnect, TlsStream as PgTlsStream};
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use sha2::{Digest, Sha256, Sha384, Sha512};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_rustls::TlsConnector;
use x509_parser::oid_registry::{
    OID_PKCS1_MD5WITHRSAENC, OID_PKCS1_SHA1WITHRSA, OID_PKCS1_SHA256WITHRSA,
    OID_PKCS1_SHA384WITHRSA, OID_PKCS1_SHA512WITHRSA, OID_SHA1_WITH_RSA, OID_SIG_DSA_WITH_SHA1,
    OID_SIG_ECDSA_WITH_SHA256, OID_SIG_ECDSA_WITH_SHA384, OID_SIG_ECDSA_WITH_SHA512,
};
use x509_parser::prelude::parse_x509_certificate;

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
    use super::{parse_server_name, tls_server_end_point};
    use rustls::pki_types::ServerName;

    #[test]
    fn a_dns_name_becomes_a_dns_server_name() {
        assert!(matches!(
            parse_server_name("db.example.com"),
            Ok(ServerName::DnsName(_))
        ));
    }

    #[test]
    fn an_ipv4_literal_becomes_an_ip_server_name() {
        assert!(matches!(
            parse_server_name("127.0.0.1"),
            Ok(ServerName::IpAddress(_))
        ));
    }

    #[test]
    fn an_ipv6_literal_drops_its_zone_and_brackets() {
        for literal in ["fe80::1%eth0", "[fe80::1%eth0]"] {
            match parse_server_name(literal) {
                Ok(ServerName::IpAddress(address)) => {
                    assert_eq!(std::net::IpAddr::from(address).to_string(), "fe80::1");
                }
                other => panic!("{literal} should parse as an IPv6 address: {other:?}"),
            }
        }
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
        let mut connector = super::MakeRustlsConnect::new(config);

        let result = <super::MakeRustlsConnect as postgres::tls::MakeTlsConnect<
            postgres::Socket,
        >>::make_tls_connect(&mut connector, "");

        assert!(
            result.is_ok(),
            "an empty domain must not fail before SSLRequest"
        );
    }

    #[test]
    fn an_empty_host_is_an_input_error() {
        assert!(parse_server_name("").is_err());
    }

    #[test]
    fn a_certificate_that_is_not_x509_has_no_channel_binding() {
        assert!(tls_server_end_point(b"not a certificate").is_none());
    }
}
