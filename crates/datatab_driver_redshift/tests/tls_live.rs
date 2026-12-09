//! End-to-end TLS against a throwaway PostgreSQL container, through the
//! Redshift driver. No local Redshift engine exists; the wire client is the
//! same, so this proves the driver wiring, not cluster behaviour.
//!
//! Covers the real connection path: `verify-full` with a one-certificate CA
//! file, `verify-full` with a two-certificate bundle whose second certificate
//! signed the server, an `openssl req -x509` self-signed server certificate
//! pinned in `verify-full` and `verify-ca`, the same certificate refused when
//! it is not pinned, and `require`.
//!
//! Needs Docker, the local `postgres:17-alpine` image and the `openssl`
//! command. Certificates are generated when the test runs and removed after it.
//!
//! ```text
//! DATATAB_TEST_SLOT=main DATATAB_TEST_SCRATCH=/tmp/datatab-tls-live \
//!   cargo test -p datatab_driver_redshift --test tls_live --locked \
//!   -- --ignored --nocapture
//! ```

#![allow(
    clippy::unwrap_used,
    clippy::unwrap_in_result,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::result_large_err
)]

use datatab_core::secrecy::SecretString;
use datatab_core::{Connection, ConnectionProfile, DbConfig, DbDriver, DbError};
use datatab_driver_redshift::RedshiftDriver;
use datatab_test_support::containers;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const IMAGE: &str = "postgres:17-alpine";
const FAKE_PASSWORD: &str = "not-a-real-password";

const PG_HBA: &str = "local all all trust\n\
     hostssl all all 0.0.0.0/0 scram-sha-256\n\
     hostnossl all all 0.0.0.0/0 reject\n";

const MAKE_CERTIFICATES: &str = r#"set -e
# Two independent CAs.
openssl req -x509 -newkey rsa:2048 -nodes -keyout ca1.key -out ca1.pem -days 2 \
  -subj "/CN=CA1" -sha256 -addext "basicConstraints=critical,CA:TRUE" \
  -addext "keyUsage=critical,keyCertSign"
openssl req -x509 -newkey rsa:2048 -nodes -keyout ca2.key -out ca2.pem -days 2 \
  -subj "/CN=CA2" -sha256 -addext "basicConstraints=critical,CA:TRUE" \
  -addext "keyUsage=critical,keyCertSign"
cat ca1.pem ca2.pem > bundle.pem
# A server certificate signed by CA2, with DNS and IP SANs.
openssl req -newkey rsa:2048 -nodes -keyout server.key -out server.csr -subj "/CN=localhost"
printf "basicConstraints=CA:FALSE\nsubjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n" > server.ext
openssl x509 -req -in server.csr -CA ca2.pem -CAkey ca2.key -CAcreateserial \
  -out server.pem -days 2 -sha256 -extfile server.ext
# The Owner's pinned shape: openssl req -x509, self-signed, CA:TRUE, with SAN.
openssl req -x509 -newkey rsa:2048 -nodes -keyout pinned.key -out pinned.pem -days 2 \
  -subj "/CN=localhost" -sha256 -addext "basicConstraints=critical,CA:TRUE" \
  -addext "subjectAltName=DNS:localhost,IP:127.0.0.1"
"#;

fn run_command(command: &mut Command) -> String {
    let output = command.output().expect("failed to start command");
    assert!(
        output.status.success(),
        "{:?} failed: {}",
        command.get_program(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A container serving one TLS certificate, and the throwaway certificate
/// folder. Dropping it removes both.
struct TlsPostgres {
    container: String,
    certificates: PathBuf,
}

impl TlsPostgres {
    fn start(server_cert: &str, server_key: &str) -> Self {
        let scratch = std::env::var_os("DATATAB_TEST_SCRATCH")
            .map_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")), PathBuf::from);
        let certificates = scratch.join("tls-live-certificates");
        fs::create_dir_all(&certificates).expect("create certificate folder");
        fs::write(certificates.join("pg_hba.conf"), PG_HBA).expect("write pg_hba.conf");
        run_command(
            Command::new("sh")
                .args(["-c", MAKE_CERTIFICATES])
                .current_dir(&certificates),
        );

        let slot = std::env::var("DATATAB_TEST_SLOT").unwrap_or_else(|_| "local".to_string());
        let container = format!("datatab-{slot}-postgres");
        // A previous failed run must not keep the name.
        if let Err(error) = Command::new("docker")
            .args(["rm", "-f", &container])
            .output()
        {
            eprintln!("failed to remove stale container {container}: {error}");
        }

        let container_script = format!(
            "install -d -o postgres -m 700 /run/pgtls \
             && install -o postgres -m 600 /tls/{server_key} /run/pgtls/server.key \
             && install -o postgres -m 644 /tls/{server_cert} /run/pgtls/server.crt \
             && install -o postgres -m 600 /tls/pg_hba.conf /run/pgtls/pg_hba.conf \
             && exec docker-entrypoint.sh postgres -c ssl=on \
             -c ssl_cert_file=/run/pgtls/server.crt -c ssl_key_file=/run/pgtls/server.key \
             -c hba_file=/run/pgtls/pg_hba.conf"
        );
        run_command(
            Command::new("docker")
                .args(["run", "-d", "--name", &container, "--memory=512m"])
                .args(["--tmpfs", "/var/lib/postgresql/data"])
                .args(["-p", "127.0.0.1::5432"])
                .args(["-v", &format!("{}:/tls:ro", certificates.display())])
                .args(["-e", &format!("POSTGRES_PASSWORD={FAKE_PASSWORD}")])
                .args(["--entrypoint", "sh", IMAGE, "-c", &container_script]),
        );

        Self {
            container,
            certificates,
        }
    }

    fn port(&self) -> u16 {
        let published =
            run_command(Command::new("docker").args(["port", &self.container, "5432/tcp"]));
        let port = published.rsplit(':').next().expect("published port");
        port.parse().expect("published port number")
    }

    fn file(&self, name: &str) -> PathBuf {
        self.certificates.join(name)
    }
}

impl Drop for TlsPostgres {
    fn drop(&mut self) {
        if let Err(error) = Command::new("docker")
            .args(["rm", "-f", &self.container])
            .output()
        {
            eprintln!("failed to remove container {}: {error}", self.container);
        }
        if let Err(error) = fs::remove_dir_all(&self.certificates) {
            eprintln!("failed to remove {}: {error}", self.certificates.display());
        }
    }
}

fn connect(ssl_mode: &str, port: u16, ca_path: &Path) -> Result<Box<dyn Connection>, DbError> {
    let profile = ConnectionProfile::new(
        "tls-live",
        DbConfig::Redshift {
            use_uri: false,
            uri: None,
            host: "localhost".to_string(),
            port,
            user: "postgres".to_string(),
            database: "postgres".to_string(),
            ssl_mode: Some(ssl_mode.to_string()),
            ssl_root_cert_path: Some(ca_path.display().to_string()),
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
            ssh_tunnel: None,
            ssh_tunnel_profile_id: None,
        },
    );

    let password = SecretString::from(FAKE_PASSWORD.to_string());
    RedshiftDriver::new().connect_with_secrets(&profile, Some(&password), None)
}

fn connect_ready(ssl_mode: &str, port: u16, ca_path: &Path) -> Box<dyn Connection> {
    containers::retry_db_operation(Duration::from_secs(30), || connect(ssl_mode, port, ca_path))
        .unwrap_or_else(|error| panic!("{ssl_mode} never connected: {error:?}"))
}

#[test]
#[ignore = "requires a Docker daemon, the postgres:17-alpine image and the openssl command"]
fn the_real_redshift_path_handles_ca_bundles_and_pinned_certificates() {
    let server = TlsPostgres::start("server.pem", "server.key");
    let port = server.port();
    let ca2 = server.file("ca2.pem");
    let bundle = server.file("bundle.pem");

    connect_ready("verify-full", port, &ca2)
        .ping()
        .expect("verify-full with a one-certificate CA");
    connect_ready("verify-full", port, &bundle)
        .ping()
        .expect("verify-full with a two-certificate bundle");
    connect_ready("require", port, &ca2)
        .ping()
        .expect("require");
    drop(server);

    let pinned = TlsPostgres::start("pinned.pem", "pinned.key");
    let port = pinned.port();
    let pinned_ca = pinned.file("pinned.pem");
    let other_ca = pinned.file("ca2.pem");

    connect_ready("verify-full", port, &pinned_ca)
        .ping()
        .expect("pinned openssl req -x509 certificate in verify-full");
    connect_ready("verify-ca", port, &pinned_ca)
        .ping()
        .expect("pinned openssl req -x509 certificate in verify-ca");
    assert!(
        connect("verify-full", port, &other_ca).is_err(),
        "the self-signed certificate must be refused when it is not pinned"
    );
}
