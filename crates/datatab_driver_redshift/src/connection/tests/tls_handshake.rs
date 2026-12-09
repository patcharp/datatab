//! Real TLS handshakes in the test process for the Redshift TLS policy, with
//! certificates made by the `openssl` command at test time. Ignored by default
//! because they need that command; run them with `--ignored`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::fs;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned};
use x509_parser::prelude::parse_x509_certificate;

use crate::connection::TlsVerification;
use crate::tls_adapter::{
    Policy, RedshiftServerVerifier, RedshiftTlsCerts, build_client_config, load_root_certificates,
};

const IO_TIMEOUT: Duration = Duration::from_secs(10);

// Test-only X.509 v1 certificate whose issuer differs from its subject, and
// its public test key. Generated for this test; not a secret.
const TEST_V1_NON_SELF_SIGNED_PEM: &str = r#"-----BEGIN CERTIFICATE-----
MIICrTCCAZUCFGOAR7ptv6WLESpjUObx8YcPDCggMA0GCSqGSIb3DQEBCwUAMBQx
EjAQBgNVBAMMCXYxLWlzc3VlcjAeFw0yNjEyMDcxOTUzNTFaFw0zNjEyMDUxOTUz
NTFaMBIxEDAOBgNVBAMMB3YxLWxlYWYwggEiMA0GCSqGSIb3DQEBAQUAA4IBDwAw
ggEKAoIBAQCeHfQ5gFXEfW/gH6WqVOOcTCrM/L2A2la/v3SAw4NIMDpLCIvrwIXl
hbA3XSB8MSuTXsWQqFN2Cl61fEcXwxJwH34B6NlwUWTJFQeWRfDLnGvodmIbx8XR
3o7U93JCaOWdDXi0icfnwsaUnREJfFt+bJRfTI9K8bxbCymAIZRwzgNzd186AA53
4RwrQ2qkaEaX0JTmrwYk/MXUbr2AKrXMAH+3Z2zPdA8o+LS6z0vKiaZjnyOqwg8e
BvlHF6iP2R4qGCQhH6yS5TL68O0x9kV4fP5GZpFYcpWnCEbg08ic5nxvC//svz6l
dRve8KqIiaH5Ii8hMPyXUML2wMbOh1kBAgMBAAEwDQYJKoZIhvcNAQELBQADggEB
AEVVYv7o8unMVIyz/kUgy1ZEGE0gzxgmre/dYbWsC59eobSceBZvjaAQCU2N2H0A
doN22ZXNtoS/vSV1WB78eoxXPebSIw82IgqstahmD2m7/tg1Xwb7v7uIlMCyodvL
8aKTHOoj9PM7NxbKdvEJgxzycgDJ+KV0BdV5qRo/cYBrw5XzrUiiKWd4SS4Z3F96
7eaI8cBlU+go/A9Vl/vjdFU4ifZE0ZEEqicL7LwtfgMzr2CEZMK66b5ukCiRrTVz
HUgZaajYJlbb2XGBOlBGtUsZ12TiBLlCIbD0CDbt3BPpz03A9S3up6kRf/4pABIS
lLvByIRo8Otcwdnt0+Uq6eE=
-----END CERTIFICATE-----
"#;
const TEST_V1_NON_SELF_SIGNED_KEY_PEM: &str = r#"-----BEGIN PRIVATE KEY-----
MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQCeHfQ5gFXEfW/g
H6WqVOOcTCrM/L2A2la/v3SAw4NIMDpLCIvrwIXlhbA3XSB8MSuTXsWQqFN2Cl61
fEcXwxJwH34B6NlwUWTJFQeWRfDLnGvodmIbx8XR3o7U93JCaOWdDXi0icfnwsaU
nREJfFt+bJRfTI9K8bxbCymAIZRwzgNzd186AA534RwrQ2qkaEaX0JTmrwYk/MXU
br2AKrXMAH+3Z2zPdA8o+LS6z0vKiaZjnyOqwg8eBvlHF6iP2R4qGCQhH6yS5TL6
8O0x9kV4fP5GZpFYcpWnCEbg08ic5nxvC//svz6ldRve8KqIiaH5Ii8hMPyXUML2
wMbOh1kBAgMBAAECggEAQjvv+0pcIzQccjkvj3uB4Q4y+61/wIM1xZrwtaOw0cOK
F7ZbzoTWUgA/geGb4wpB47jWb7NjStYrOED4EucfSSKYCTq+IwOlgWoyxGtF5DUB
Kt60WEjGABUHpgSFs3X3gWOMRaxVtirsPoLRCTUzqnDXclhCyjUbHtQ9LTRj1yB8
kMF5MnWgg2rtEGLACpAjIHh0/N+wf+v1D1EwnCa8cn+gFgjtaL2xIHsy8cI8kZ5j
Qn0vhl0fC2idTEqYXRIT0y1dMGl2O7khlNPWMne/iIweiuDSpobVQ5L43OWJfKdP
gmPsVthse//9S1MOFvu1sMCBz74lQr788CR6qp5ShQKBgQDVJ9NIFXO2OwLLuo2S
ow9ikQz8wPF1hhMsmfTTVUpFih/ENVY8Ds9UOb6UsISahpXtbZNj89OoAUs1tYGF
TPOEgMIZyvzRSf8SJmnQvKdY7w1a6tx/L9dgpxKhBLEQhz99WidGmqfOBR6bbRMd
1qkoNb/ChC6AlPUy8wrLj4aSOwKBgQC95g3DFmwlRqybedKWvuxjOTT94WG4IAzw
ybJvNFkDzhj+hVl0jG6EBvAD42n+VpCxHE/IvtLTKmz/h43B/FlTJw3qzSLXW3Fp
0Uwjs3EEKenql2vX9TYnVbqdy4PC1aWwe9Z1igjcolkB5rbPP0iQjJ3ifRmQVrpr
cMXC21Px8wKBgDq050oZLm9oPVLjJI7YfipFjPAoK9iUfr9v/7Ac84HHkww1LHUK
Fyw5YzYMj9kHbE+iOE/1HbxN7urx/KQ8F23NEKiN8aeq26eiEM6+xtCFtoXt3aDi
Ck3Cdi0G38WPmnrp05tsiP8DBfUEy5kSQDCk7RWj1jLv08Cek8CQ3R11AoGBAIdi
8QTZg5i/3meqXt1imR3Ut1cZzJV9JDy3UCPAaoYv9dngMHrLdC9k0tGy3OqbxOTA
jpFMmvo6ESPM/OAEjZqfCWkRf3mSlDUhJut9D2Isj7zU3+pDxKwejsHZSsMplstQ
PwHlu5Oxm0ujtUnkkFOeLSJAlm01qArZh+T4gczJAoGBAKpwP0k3RILqyh06cypK
qzN4369S71+dzDmkbodq19oE5MXX2vNWWmilZKeM36SdlAhdcaIYV8Fu0QFxlA5K
+BYWz7wNk+CtQsE7MUuMsknjXyefEGMecCVFAERJ9rKrIvSYQmHDnGCPqaJ11jYj
LEP0GPEpIA/AuQm7QUHSZYKD
-----END PRIVATE KEY-----
"#;

const MAKE_CERTIFICATES: &str = r#"set -e
# CA1 and CA2, two independent roots.
openssl req -x509 -newkey rsa:2048 -nodes -keyout ca1.key -out ca1.pem -days 2 \
  -subj "/CN=CA1" -sha256 -addext "basicConstraints=critical,CA:TRUE" \
  -addext "keyUsage=critical,keyCertSign"
openssl req -x509 -newkey rsa:2048 -nodes -keyout ca2.key -out ca2.pem -days 2 \
  -subj "/CN=CA2" -sha256 -addext "basicConstraints=critical,CA:TRUE" \
  -addext "keyUsage=critical,keyCertSign"
# A server certificate signed by CA2, with both a DNS and an IP SAN.
openssl req -newkey rsa:2048 -nodes -keyout server.key -out server.csr -subj "/CN=localhost"
printf "basicConstraints=CA:FALSE\nsubjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n" > server.ext
openssl x509 -req -in server.csr -CA ca2.pem -CAkey ca2.key -CAcreateserial \
  -out server.pem -days 2 -sha256 -extfile server.ext
openssl x509 -req -in server.csr -CA ca2.pem -CAkey ca2.key -CAcreateserial \
  -out sha1-server.pem -days 2 -sha1 -extfile server.ext
# Pinned: CA:TRUE with SAN, CN-only CA:TRUE, and a v1 CN-only certificate.
openssl req -x509 -newkey rsa:2048 -nodes -keyout pinned.key -out pinned.pem -days 2 \
  -subj "/CN=localhost" -sha256 -addext "basicConstraints=critical,CA:TRUE" \
  -addext "subjectAltName=DNS:localhost,IP:127.0.0.1"
openssl req -x509 -newkey rsa:2048 -nodes -keyout cn.key -out cn.pem -days 2 \
  -subj "/CN=localhost" -sha256 -addext "basicConstraints=critical,CA:TRUE"
printf '[req]\ndistinguished_name=dn\nprompt=no\n[dn]\nCN=localhost\n' > v1.cnf
openssl req -x509 -x509v1 -newkey rsa:2048 -nodes -keyout v1.key -out v1.pem -days 2 \
  -sha256 -config v1.cnf
# Client certificates for mutual TLS, and PKCS#1 / SEC1 copies of their keys.
openssl req -newkey rsa:2048 -nodes -keyout client.key -out client.csr -subj "/CN=postgres"
printf "basicConstraints=CA:FALSE\nextendedKeyUsage=clientAuth\n" > client.ext
openssl x509 -req -in client.csr -CA ca1.pem -CAkey ca1.key -CAcreateserial \
  -out client.pem -days 2 -sha256 -extfile client.ext
openssl rsa -in client.key -traditional -out client-pkcs1.key
openssl req -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
  -keyout ec-client.key -out ec-client.csr -subj "/CN=postgres-ec"
openssl x509 -req -in ec-client.csr -CA ca1.pem -CAkey ca1.key -CAcreateserial \
  -out ec-client.pem -days 2 -sha256 -extfile client.ext
openssl ec -in ec-client.key -out ec-client-sec1.key
# A self-signed CA:FALSE leaf, and a certificate signed by its key.
openssl req -x509 -newkey rsa:2048 -nodes -keyout leaf.key -out leaf.pem -days 2 \
  -subj "/CN=leaf" -sha256 -addext "basicConstraints=critical,CA:FALSE" \
  -addext "keyUsage=critical,digitalSignature,keyEncipherment" \
  -addext "extendedKeyUsage=serverAuth"
openssl req -newkey rsa:2048 -nodes -keyout forged.key -out forged.csr \
  -subj "/CN=evil.example"
printf "basicConstraints=CA:FALSE\nsubjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n" > forged.ext
openssl x509 -req -in forged.csr -CA leaf.pem -CAkey leaf.key -CAcreateserial \
  -out forged.pem -days 2 -sha256 -extfile forged.ext
# A certificate signed by the v1 non-self-signed fixture.
openssl req -newkey rsa:2048 -nodes -keyout forged-v1.key -out forged-v1.csr \
  -subj "/CN=evil.example"
printf "basicConstraints=CA:FALSE\nsubjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\n" > forged-v1.ext
openssl x509 -req -in forged-v1.csr -CA v1-nonself.pem -CAkey v1-nonself.key \
  -CAcreateserial -out forged-v1.pem -days 2 -sha256 -extfile forged-v1.ext

"#;

/// A throwaway folder that holds generated certificates and removes them on
/// drop.
struct Certificates {
    directory: PathBuf,
}

impl Certificates {
    fn make() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);

        let directory = std::env::temp_dir().join(format!(
            "datatab_pg_tls_handshake_{}_{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).expect("create certificate folder");

        let certificates = Self { directory };
        fs::write(
            certificates.file("v1-nonself.pem"),
            TEST_V1_NON_SELF_SIGNED_PEM,
        )
        .expect("write v1 non-self-signed fixture");
        fs::write(
            certificates.file("v1-nonself.key"),
            TEST_V1_NON_SELF_SIGNED_KEY_PEM,
        )
        .expect("write v1 non-self-signed key fixture");

        let output = Command::new("sh")
            .args(["-c", MAKE_CERTIFICATES])
            .current_dir(&certificates.directory)
            .output()
            .expect("start openssl");
        assert!(
            output.status.success(),
            "openssl failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        certificates
    }

    fn file(&self, name: &str) -> String {
        self.directory.join(name).to_string_lossy().into_owned()
    }

    fn bundle(&self, name: &str, parts: &[&str]) -> String {
        let mut bytes = Vec::new();
        for part in parts {
            bytes.extend(fs::read(self.file(part)).expect("read certificate"));
        }
        let path = self.file(name);
        fs::write(&path, bytes).expect("write bundle");
        path
    }
}

impl Drop for Certificates {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.directory) {
            eprintln!("failed to remove {}: {error}", self.directory.display());
        }
    }
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

fn certificates(path: &str) -> Vec<CertificateDer<'static>> {
    let bytes = fs::read(path).expect("read certificate file");
    rustls_pemfile::certs(&mut bytes.as_slice())
        .collect::<Result<Vec<_>, _>>()
        .expect("parse certificate file")
}

fn private_key(path: &str) -> PrivateKeyDer<'static> {
    let bytes = fs::read(path).expect("read key file");
    rustls_pemfile::private_key(&mut bytes.as_slice())
        .expect("parse key file")
        .expect("key file holds a key")
}

#[derive(Debug)]
struct FixedCert(Arc<CertifiedKey>);

impl ResolvesServerCert for FixedCert {
    fn resolve(&self, _client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.0.clone())
    }
}

/// Builds a server that presents `certificate` but signs the handshake with
/// `key`. `CertifiedKey::new` does not check the pair, which lets the P4 test
/// present a certificate whose key the server does not hold.
fn server_config(
    certificate: &str,
    key: &str,
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> Arc<ServerConfig> {
    let provider = provider();
    let signing_key = provider
        .key_provider
        .load_private_key(private_key(key))
        .expect("load signing key");
    let certified = CertifiedKey::new(certificates(certificate), signing_key);
    Arc::new(
        ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(versions)
            .expect("usable protocol versions")
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(FixedCert(Arc::new(certified)))),
    )
}

fn mutual_server_config(
    certificate: &str,
    key: &str,
    client_ca: &str,
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> Arc<ServerConfig> {
    let provider = provider();
    let mut client_roots = RootCertStore::empty();
    for root in certificates(client_ca) {
        client_roots.add(root).expect("add client root");
    }
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(client_roots),
        provider.clone(),
    )
    .build()
    .expect("client certificate verifier");
    let signing_key = provider
        .key_provider
        .load_private_key(private_key(key))
        .expect("load signing key");
    let certified = CertifiedKey::new(certificates(certificate), signing_key);
    Arc::new(
        ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(versions)
            .expect("usable protocol versions")
            .with_client_cert_verifier(verifier)
            .with_cert_resolver(Arc::new(FixedCert(Arc::new(certified)))),
    )
}

fn serve_once(config: Arc<ServerConfig>) -> (u16, std::thread::JoinHandle<Result<(), String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind server");
    listener
        .set_nonblocking(true)
        .expect("nonblocking listener");
    let port = listener.local_addr().expect("server address").port();

    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + IO_TIMEOUT;
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err("no client connected before the timeout".to_string());
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => return Err(error.to_string()),
            }
        };
        stream
            .set_nonblocking(false)
            .map_err(|error| error.to_string())?;
        stream
            .set_read_timeout(Some(IO_TIMEOUT))
            .map_err(|error| error.to_string())?;
        let connection = ServerConnection::new(config).map_err(|error| error.to_string())?;
        let mut stream = StreamOwned::new(connection, stream);
        let mut request = [0u8; 4];
        stream
            .read_exact(&mut request)
            .map_err(|error| error.to_string())?;
        stream
            .write_all(b"pong")
            .map_err(|error| error.to_string())?;
        stream.flush().map_err(|error| error.to_string())
    });

    (port, server)
}

fn connect(
    port: u16,
    config: Arc<rustls::ClientConfig>,
    server_name: &str,
) -> Result<(), io::Error> {
    let stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    let name = ServerName::try_from(server_name.to_string())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let connection = ClientConnection::new(config, name).map_err(io::Error::other)?;
    let mut stream = StreamOwned::new(connection, stream);
    stream.write_all(b"ping")?;
    let mut reply = [0u8; 4];
    stream.read_exact(&mut reply)?;
    assert_eq!(&reply, b"pong");
    Ok(())
}

fn trusted_config(ca_path: &str, verify_full: bool) -> Arc<rustls::ClientConfig> {
    let files = RedshiftTlsCerts {
        root_cert_path: Some(ca_path.to_string()),
        ..Default::default()
    };
    build_client_config(
        TlsVerification {
            chain: true,
            hostname: verify_full,
        },
        &files,
        false,
    )
    .expect("build client config")
}

fn insecure_config() -> Arc<rustls::ClientConfig> {
    build_client_config(
        TlsVerification {
            chain: false,
            hostname: false,
        },
        &RedshiftTlsCerts::default(),
        false,
    )
    .expect("build the require/prefer config")
}

fn insecure_handshake(
    certificates: &Certificates,
    server_certificate: &str,
    server_key: &str,
) -> Result<(), io::Error> {
    let config = server_config(
        &certificates.file(server_certificate),
        &certificates.file(server_key),
        all_versions(),
    );
    let (port, server) = serve_once(config);
    let outcome = connect(port, insecure_config(), "localhost");
    let server_outcome = server
        .join()
        .map_err(|_| io::Error::other("server thread panicked"))?;
    if outcome.is_ok() {
        assert_eq!(server_outcome, Ok(()), "the server must complete its side");
    }
    outcome
}

fn handshake(
    certificates: &Certificates,
    server_certificate: &str,
    server_key: &str,
    ca_path: &str,
    verify_full: bool,
    server_name: &str,
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> Result<(), io::Error> {
    let config = server_config(
        &certificates.file(server_certificate),
        &certificates.file(server_key),
        versions,
    );
    let client = trusted_config(ca_path, verify_full);
    let (port, server) = serve_once(config);
    let outcome = connect(port, client, server_name);
    let server_outcome = server
        .join()
        .map_err(|_| io::Error::other("server thread panicked"))?;
    if outcome.is_ok() {
        assert_eq!(server_outcome, Ok(()), "the server must complete its side");
    }
    outcome
}

fn all_versions() -> &'static [&'static rustls::SupportedProtocolVersion] {
    rustls::DEFAULT_VERSIONS
}

static TLS12_VERSIONS: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS12];
static TLS13_VERSIONS: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS13];

fn tls12() -> &'static [&'static rustls::SupportedProtocolVersion] {
    TLS12_VERSIONS
}

fn tls13() -> &'static [&'static rustls::SupportedProtocolVersion] {
    TLS13_VERSIONS
}

#[test]
#[ignore = "requires the openssl command"]
fn verify_full_trusts_a_certificate_signed_by_the_only_ca() {
    let certificates = Certificates::make();
    let ca = certificates.file("ca2.pem");

    let outcome = handshake(
        &certificates,
        "server.pem",
        "server.key",
        &ca,
        true,
        "localhost",
        all_versions(),
    );

    assert!(outcome.is_ok(), "{outcome:?}");
}

#[test]
#[ignore = "requires the openssl command"]
fn verify_full_trusts_a_certificate_signed_by_the_second_ca_in_a_bundle() {
    let certificates = Certificates::make();
    let bundle = certificates.bundle("bundle.pem", &["ca1.pem", "ca2.pem"]);

    let outcome = handshake(
        &certificates,
        "server.pem",
        "server.key",
        &bundle,
        true,
        "localhost",
        all_versions(),
    );

    assert!(
        outcome.is_ok(),
        "the second CA of the bundle must be trusted: {outcome:?}"
    );
}

#[test]
#[ignore = "requires the openssl command"]
fn verify_full_rejects_a_certificate_signed_by_an_unknown_ca() {
    let certificates = Certificates::make();
    let ca = certificates.file("ca1.pem");

    let outcome = handshake(
        &certificates,
        "server.pem",
        "server.key",
        &ca,
        true,
        "localhost",
        all_versions(),
    );

    assert!(outcome.is_err(), "an unknown CA must be rejected");
}

#[test]
#[ignore = "requires the openssl command"]
fn verify_ca_skips_the_hostname_but_verify_full_checks_it() {
    let certificates = Certificates::make();
    let ca = certificates.file("ca2.pem");

    let verify_ca = handshake(
        &certificates,
        "server.pem",
        "server.key",
        &ca,
        false,
        "wrong.example",
        all_versions(),
    );
    assert!(
        verify_ca.is_ok(),
        "verify-ca must not check the name: {verify_ca:?}"
    );

    let verify_full = handshake(
        &certificates,
        "server.pem",
        "server.key",
        &ca,
        true,
        "wrong.example",
        all_versions(),
    );
    assert!(verify_full.is_err(), "verify-full must check the name");
}

#[test]
#[ignore = "requires the openssl command"]
fn a_pinned_ca_true_certificate_connects_in_verify_full() {
    let certificates = Certificates::make();
    let ca = certificates.file("pinned.pem");

    let outcome = handshake(
        &certificates,
        "pinned.pem",
        "pinned.key",
        &ca,
        true,
        "localhost",
        all_versions(),
    );

    assert!(outcome.is_ok(), "{outcome:?}");
}

#[test]
#[ignore = "requires the openssl command"]
fn a_pinned_certificate_is_rejected_when_it_is_not_in_the_ca_file() {
    let certificates = Certificates::make();
    let ca = certificates.file("ca2.pem");

    let outcome = handshake(
        &certificates,
        "pinned.pem",
        "pinned.key",
        &ca,
        true,
        "localhost",
        all_versions(),
    );

    assert!(
        outcome.is_err(),
        "a CA:TRUE self-signed certificate that is not pinned must stay rejected"
    );
}

#[test]
#[ignore = "requires the openssl command"]
fn a_pinned_v1_cn_only_certificate_connects_in_verify_full() {
    let certificates = Certificates::make();
    let ca = certificates.file("v1.pem");

    for versions in [tls12(), tls13()] {
        let outcome = handshake(
            &certificates,
            "v1.pem",
            "v1.key",
            &ca,
            true,
            "localhost",
            versions,
        );
        assert!(
            outcome.is_ok(),
            "a pinned v1 certificate must connect: {outcome:?}"
        );
    }
}

#[test]
#[ignore = "requires the openssl command"]
fn a_pinned_v1_certificate_still_checks_the_hostname() {
    let certificates = Certificates::make();
    let ca = certificates.file("v1.pem");

    let verify_ca = handshake(
        &certificates,
        "v1.pem",
        "v1.key",
        &ca,
        false,
        "wrong.example",
        all_versions(),
    );
    assert!(
        verify_ca.is_ok(),
        "verify-ca does not check the name: {verify_ca:?}"
    );

    let verify_full = handshake(
        &certificates,
        "v1.pem",
        "v1.key",
        &ca,
        true,
        "wrong.example",
        all_versions(),
    );
    assert!(
        verify_full.is_err(),
        "a pinned v1 certificate must not excuse another host name"
    );
}

#[test]
#[ignore = "requires the openssl command"]
fn a_pinned_v1_certificate_checks_the_handshake_signature() {
    let certificates = Certificates::make();
    let ca = certificates.file("v1.pem");

    for versions in [tls12(), tls13()] {
        let mismatch_server = server_config(
            &certificates.file("v1.pem"),
            &certificates.file("server.key"),
            versions,
        );
        let client = trusted_config(&ca, true);
        let (port, server) = serve_once(mismatch_server);
        let outcome = connect(port, client, "localhost");
        let _server_outcome = server.join().expect("server thread panicked");

        assert!(
            outcome.is_err(),
            "the server must not complete a handshake without the pinned key"
        );
    }
}

#[test]
#[ignore = "requires the openssl command"]
fn a_pinned_certificate_is_rejected_when_it_is_expired_or_not_yet_valid() {
    let certificates = Certificates::make();
    let ca_path = certificates.file("pinned.pem");
    let pinned = load_root_certificates(&ca_path).expect("load pinned certificate");
    let mut roots = RootCertStore::empty();
    roots.add(pinned[0].clone()).expect("add root");
    let verifier = RedshiftServerVerifier {
        provider: provider(),
        policy: Policy::VerifyFull,
        roots: Arc::new(roots),
        pinned: pinned.clone(),
    };
    let name = ServerName::try_from("localhost".to_string()).expect("server name");
    let now = UnixTime::now();

    verifier
        .verify_server_cert(&pinned[0], &[], &name, &[], now)
        .expect("a current pinned certificate is valid");

    let future = UnixTime::since_unix_epoch(Duration::from_secs(
        now.as_secs()
            .checked_add(10 * 365 * 24 * 60 * 60)
            .expect("time fits"),
    ));
    assert!(matches!(
        verifier.verify_server_cert(&pinned[0], &[], &name, &[], future),
        Err(rustls::Error::InvalidCertificate(
            rustls::CertificateError::Expired
        ))
    ));

    let past = UnixTime::since_unix_epoch(Duration::ZERO);
    assert!(matches!(
        verifier.verify_server_cert(&pinned[0], &[], &name, &[], past),
        Err(rustls::Error::InvalidCertificate(
            rustls::CertificateError::NotValidYet
        ))
    ));
}

#[test]
#[ignore = "requires the openssl command"]
fn verify_full_rejects_a_sha1_signed_certificate() {
    let certificates = Certificates::make();
    let ca = certificates.file("ca2.pem");

    let outcome = handshake(
        &certificates,
        "sha1-server.pem",
        "server.key",
        &ca,
        true,
        "localhost",
        all_versions(),
    );

    let error = outcome.expect_err("SHA-1 must be rejected");
    let rustls_error =
        crate::connection::find_rustls_error(&error).expect("the chain holds the rustls error");
    let message = crate::error_formatter::describe_rustls_error(rustls_error, "localhost:5432");
    assert!(message.contains("signed with SHA-1"), "{message}");
}

#[test]
#[ignore = "requires the openssl command"]
fn the_sslmode_require_and_prefer_modes_accept_a_pinned_certificate() {
    let certificates = Certificates::make();
    let files = RedshiftTlsCerts {
        root_cert_path: Some(certificates.file("pinned.pem")),
        ..Default::default()
    };

    for hostname in [true, false] {
        let verification = TlsVerification {
            chain: false,
            hostname,
        };
        let config = build_client_config(verification, &files, false);
        assert!(config.is_ok());
    }
}

#[test]
#[ignore = "requires the openssl command"]
fn verify_ca_accepts_a_pinned_v1_certificate_with_a_wrong_name() {
    let certificates = Certificates::make();
    let ca = certificates.file("v1.pem");

    let outcome = handshake(
        &certificates,
        "v1.pem",
        "v1.key",
        &ca,
        false,
        "wrong.example",
        all_versions(),
    );

    assert!(outcome.is_ok(), "{outcome:?}");
}

#[test]
#[ignore = "requires the openssl command"]
fn the_client_config_has_no_alpn_unless_direct_negotiation_is_used() {
    let certificates = Certificates::make();
    let files = RedshiftTlsCerts {
        root_cert_path: Some(certificates.file("ca2.pem")),
        ..Default::default()
    };
    let verification = TlsVerification {
        chain: true,
        hostname: true,
    };

    let normal = build_client_config(verification, &files, false).expect("config");
    let direct = build_client_config(verification, &files, true).expect("config");

    assert!(normal.alpn_protocols.is_empty());
    assert_eq!(direct.alpn_protocols, vec![b"postgresql".to_vec()]);
}

#[test]
#[ignore = "requires the openssl command"]
fn mutual_tls_with_a_client_certificate_completes_a_handshake() {
    let certificates = Certificates::make();
    let server = mutual_server_config(
        &certificates.file("server.pem"),
        &certificates.file("server.key"),
        &certificates.file("ca1.pem"),
        all_versions(),
    );
    let files = RedshiftTlsCerts {
        root_cert_path: Some(certificates.file("ca2.pem")),
        client_cert_path: Some(certificates.file("client.pem")),
        client_key_path: Some(certificates.file("client.key")),
    };
    let client = build_client_config(
        TlsVerification {
            chain: true,
            hostname: true,
        },
        &files,
        false,
    )
    .expect("build client config");

    let (port, server_handle) = serve_once(server);
    let outcome = connect(port, client, "localhost");
    let server_outcome = server_handle.join().expect("server thread panicked");

    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(server_outcome, Ok(()));
}

#[test]
#[ignore = "requires the openssl command"]
fn client_keys_in_pkcs8_pkcs1_and_sec1_load_and_a_mismatch_is_refused() {
    let certificates = Certificates::make();
    let ca = certificates.file("ca2.pem");

    for (certificate, key) in [
        ("client.pem", "client.key"),
        ("client.pem", "client-pkcs1.key"),
        ("ec-client.pem", "ec-client-sec1.key"),
    ] {
        let files = RedshiftTlsCerts {
            root_cert_path: Some(ca.clone()),
            client_cert_path: Some(certificates.file(certificate)),
            client_key_path: Some(certificates.file(key)),
        };
        let config = build_client_config(
            TlsVerification {
                chain: true,
                hostname: true,
            },
            &files,
            false,
        );
        assert!(config.is_ok(), "{certificate} with {key}: {config:?}");
    }

    let mismatched = RedshiftTlsCerts {
        root_cert_path: Some(ca),
        client_cert_path: Some(certificates.file("client.pem")),
        client_key_path: Some(certificates.file("server.key")),
    };
    let error = build_client_config(
        TlsVerification {
            chain: true,
            hostname: true,
        },
        &mismatched,
        false,
    )
    .expect_err("a mismatched key must be refused");
    assert!(error.to_string().contains("does not match the certificate"));
}

#[test]
#[ignore = "requires the openssl command"]
fn a_certificate_signed_by_a_pinned_non_ca_leaf_is_refused() {
    let certificates = Certificates::make();
    let ca = certificates.file("leaf.pem");

    let outcome = handshake(
        &certificates,
        "forged.pem",
        "forged.key",
        &ca,
        true,
        "localhost",
        all_versions(),
    );

    assert!(
        outcome.is_err(),
        "a pinned CA:FALSE leaf must not become a trust anchor"
    );
}

#[test]
#[ignore = "requires the openssl command"]
fn a_v1_non_self_signed_certificate_is_not_a_trust_anchor() {
    let certificates = Certificates::make();
    let ca = certificates.file("v1-nonself.pem");

    let outcome = handshake(
        &certificates,
        "forged-v1.pem",
        "forged-v1.key",
        &ca,
        true,
        "localhost",
        all_versions(),
    );

    assert!(
        outcome.is_err(),
        "a v1 certificate with issuer != subject must not become a trust anchor"
    );
}

#[test]
#[ignore = "requires the openssl command"]
fn require_and_prefer_modes_complete_a_sha1_and_a_pinned_handshake() {
    let certificates = Certificates::make();

    for (certificate, key) in [
        ("sha1-server.pem", "server.key"),
        ("pinned.pem", "pinned.key"),
    ] {
        let outcome = insecure_handshake(&certificates, certificate, key);
        assert!(
            outcome.is_ok(),
            "{certificate} must complete with the require/prefer verifier: {outcome:?}"
        );
    }
}

#[test]
#[ignore = "requires the openssl command"]
fn only_ca_v3_and_self_signed_v1_are_trust_anchors() {
    let certificates = Certificates::make();

    for (file, expected) in [
        ("ca2.pem", true),
        ("leaf.pem", false),
        ("v1.pem", true),
        ("v1-nonself.pem", false),
    ] {
        let bytes = fs::read(certificates.file(file)).expect("read certificate");
        let mut reader = bytes.as_slice();
        let der = rustls_pemfile::certs(&mut reader)
            .next()
            .expect("one PEM certificate")
            .expect("parse PEM certificate");
        let (remainder, certificate) =
            parse_x509_certificate(der.as_ref()).expect("parse certificate");
        assert!(remainder.is_empty(), "{file} has trailing DER bytes");
        assert_eq!(
            crate::tls_adapter::is_user_trust_anchor(&certificate),
            expected,
            "{file}"
        );
    }
}

#[test]
#[ignore = "requires the openssl command"]
fn mutual_tls_accepts_the_old_x509_certificate_label() {
    let certificates = Certificates::make();
    let client_pem = fs::read_to_string(certificates.file("client.pem"))
        .expect("read generated client certificate");
    let old_label = client_pem
        .replace("BEGIN CERTIFICATE", "BEGIN X509 CERTIFICATE")
        .replace("END CERTIFICATE", "END X509 CERTIFICATE");
    let old_label_path = certificates.file("client-x509.pem");
    fs::write(&old_label_path, old_label).expect("write old-label client certificate");

    let files = RedshiftTlsCerts {
        root_cert_path: Some(certificates.file("ca2.pem")),
        client_cert_path: Some(old_label_path),
        client_key_path: Some(certificates.file("client.key")),
    };
    let client = build_client_config(
        TlsVerification {
            chain: true,
            hostname: true,
        },
        &files,
        false,
    )
    .expect("the old client certificate label must load");

    let server = mutual_server_config(
        &certificates.file("server.pem"),
        &certificates.file("server.key"),
        &certificates.file("ca1.pem"),
        all_versions(),
    );
    let (port, server_handle) = serve_once(server);
    let outcome = connect(port, client, "localhost");
    let server_outcome = server_handle.join().expect("server thread panicked");

    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(server_outcome, Ok(()));
}

#[test]
#[ignore = "requires the openssl command"]
fn client_chain_keeps_file_order_and_a_combined_key_file_loads() {
    let fixtures = Certificates::make();
    let client_pem =
        fs::read_to_string(fixtures.file("client.pem")).expect("read generated client certificate");
    let ca_pem = fs::read_to_string(fixtures.file("ca1.pem")).expect("read generated CA");
    let key_pem = fs::read_to_string(fixtures.file("client.key")).expect("read generated key");

    let chain_path = fixtures.file("client-chain.pem");
    fs::write(&chain_path, format!("{client_pem}{ca_pem}")).expect("write client chain");
    let files = RedshiftTlsCerts {
        root_cert_path: None,
        client_cert_path: Some(chain_path),
        client_key_path: Some(fixtures.file("client.key")),
    };
    let Some((chain, _)) = crate::tls_adapter::load_client_identity(&files)
        .expect("a two-certificate client chain must load")
    else {
        panic!("a two-certificate client chain must load");
    };
    let expected_client = certificates(&fixtures.file("client.pem"));
    let expected_ca = certificates(&fixtures.file("ca1.pem"));
    assert_eq!(chain.len(), 2);
    assert_eq!(chain[0].as_ref(), expected_client[0].as_ref());
    assert_eq!(chain[1].as_ref(), expected_ca[0].as_ref());

    let combined_path = fixtures.file("client-combined.pem");
    fs::write(&combined_path, format!("{client_pem}{key_pem}"))
        .expect("write combined client certificate and key");
    let combined = RedshiftTlsCerts {
        root_cert_path: None,
        client_cert_path: Some(combined_path.clone()),
        client_key_path: Some(combined_path),
    };
    assert!(
        crate::tls_adapter::load_client_identity(&combined)
            .expect("a combined certificate and key file must load")
            .is_some()
    );
}

#[test]
fn wildcard_names_cover_exactly_one_label() {
    use crate::tls_adapter::dns_name_matches;

    assert!(dns_name_matches("*.example.com", "a.example.com"));
    assert!(dns_name_matches("*.Example.COM", "A.example.com"));
    assert!(!dns_name_matches("*.example.com", "example.com"));
    assert!(!dns_name_matches("*.example.com", "a.b.example.com"));
    assert!(!dns_name_matches("a.*.example.com", "a.b.example.com"));
    assert!(dns_name_matches("localhost", "LOCALHOST"));
    assert!(!dns_name_matches("localhost", "localhost.example.com"));
}

#[test]
#[ignore = "requires the openssl command"]
fn a_pinned_san_certificate_matches_an_ip_host() {
    let certificates = Certificates::make();
    let ca = certificates.file("pinned.pem");

    let outcome = handshake(
        &certificates,
        "pinned.pem",
        "pinned.key",
        &ca,
        true,
        "127.0.0.1",
        all_versions(),
    );

    assert!(outcome.is_ok(), "{outcome:?}");
}

#[test]
#[ignore = "requires the openssl command"]
fn a_pinned_cn_only_certificate_does_not_match_an_ip_host() {
    let certificates = Certificates::make();
    let ca = certificates.file("cn.pem");

    let outcome = handshake(
        &certificates,
        "cn.pem",
        "cn.key",
        &ca,
        true,
        "127.0.0.1",
        all_versions(),
    );

    assert!(
        outcome.is_err(),
        "an IP host must equal the CN text, not the SAN-less DNS name"
    );
}
