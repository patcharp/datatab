use super::{CancelTls, NoticeBuffer, PostgresConnectParams, connect_postgres};
use crate::tls::PgTlsFiles;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const SSL_REQUEST_CODE: u32 = 80_877_103;
/// AuthenticationOk, BackendKeyData and ReadyForQuery.
const LOGIN_OK: &[u8] = b"R\0\0\0\x08\0\0\0\0K\0\0\0\x0c\0\0\0\x01\0\0\0\x02Z\0\0\0\x05I";

/// How the fake server answers an `SSLRequest`.
#[derive(Clone, Copy, PartialEq)]
enum SslAnswer {
    /// Refuses TLS, so the client continues in plaintext on the same socket.
    Refuse,
    /// Accepts TLS, then sends bytes that are not a TLS record.
    AcceptThenBreakHandshake,
    /// As above, and a later login in plaintext succeeds.
    BreakHandshakeThenAcceptLogin,
}

/// Serves PostgreSQL connections that fail authentication and returns the
/// port and the number of connections accepted.
fn spawn_server(answer: SslAnswer) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake server");
    let port = listener.local_addr().expect("local addr").port();
    let connections = Arc::new(AtomicUsize::new(0));

    std::thread::spawn({
        let connections = connections.clone();
        move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                connections.fetch_add(1, Ordering::SeqCst);
                serve(stream, answer).ok();
            }
        }
    });

    (port, connections)
}

fn serve(mut stream: TcpStream, answer: SslAnswer) -> std::io::Result<()> {
    let mut header = [0u8; 8];
    stream.read_exact(&mut header)?;
    let length = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let code = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);

    if code == SSL_REQUEST_CODE {
        match answer {
            SslAnswer::AcceptThenBreakHandshake | SslAnswer::BreakHandshakeThenAcceptLogin => {
                stream.write_all(b"S")?;
                stream.write_all(b"this is not a TLS record\n")?;
                return Ok(());
            }
            SslAnswer::Refuse => {
                stream.write_all(b"N")?;
                let mut length_bytes = [0u8; 4];
                stream.read_exact(&mut length_bytes)?;
                let mut rest = vec![0u8; u32::from_be_bytes(length_bytes) as usize - 4];
                stream.read_exact(&mut rest)?;
            }
        }
    } else {
        let mut rest = vec![0u8; length.saturating_sub(8)];
        stream.read_exact(&mut rest)?;
    }

    if answer == SslAnswer::BreakHandshakeThenAcceptLogin {
        return stream.write_all(LOGIN_OK);
    }

    stream.write_all(&error_response("28P01", "password authentication failed"))
}

fn error_response(code: &str, message: &str) -> Vec<u8> {
    let mut fields = Vec::new();
    for (tag, value) in [
        (b'S', "FATAL"),
        (b'V', "FATAL"),
        (b'C', code),
        (b'M', message),
    ] {
        fields.push(tag);
        fields.extend_from_slice(value.as_bytes());
        fields.push(0);
    }
    fields.push(0);

    let mut packet = vec![b'E'];
    packet.extend_from_slice(&(fields.len() as u32 + 4).to_be_bytes());
    packet.extend_from_slice(&fields);
    packet
}

fn connect_with_prefer(port: u16) -> Result<CancelTls, String> {
    let tls_files = PgTlsFiles::default();
    let params = PostgresConnectParams {
        host: "127.0.0.1",
        port,
        user: "datatab",
        password: Some("wrong"),
        database: "postgres",
        ssl_mode: "prefer",
        tls_files: &tls_files,
    };

    connect_postgres(&params, &NoticeBuffer::default())
        .map(|(_client, cancel_tls)| cancel_tls)
        .map_err(|error| format!("{error:?}"))
}

fn failed_prefer_connection(port: u16) -> String {
    match connect_with_prefer(port) {
        Ok(_) => panic!("this fake server never accepts a login"),
        Err(error) => error,
    }
}

#[test]
fn prefer_reports_a_server_error_without_a_plaintext_retry() {
    let (port, connections) = spawn_server(SslAnswer::Refuse);

    let error = failed_prefer_connection(port);

    assert!(
        error.contains("Authentication failed"),
        "unexpected error: {error}"
    );
    assert_eq!(connections.load(Ordering::SeqCst), 1);
}

#[test]
fn prefer_retries_in_plaintext_when_the_tls_handshake_fails() {
    let (port, connections) = spawn_server(SslAnswer::AcceptThenBreakHandshake);

    let error = failed_prefer_connection(port);

    assert!(
        error.contains("Authentication failed"),
        "unexpected error: {error}"
    );
    assert_eq!(connections.load(Ordering::SeqCst), 2);
}

#[test]
fn cancel_stays_in_plaintext_after_the_prefer_retry() {
    let (port, connections) = spawn_server(SslAnswer::BreakHandshakeThenAcceptLogin);

    let cancel_tls = connect_with_prefer(port).expect("the plaintext login succeeds");

    assert!(matches!(cancel_tls, CancelTls::Plain));
    assert_eq!(connections.load(Ordering::SeqCst), 2);
}

#[test]
fn a_rustls_error_is_found_inside_a_wrapped_io_error() {
    let error = std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        rustls::Error::General("handshake failed".to_string()),
    );

    assert!(super::find_rustls_error(&error).is_some());
}
