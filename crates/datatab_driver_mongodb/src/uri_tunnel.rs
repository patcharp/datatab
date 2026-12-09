use datatab_core::ssh_refusal::{
    LOAD_BALANCED, LOCAL_SOCKET, SEVERAL_HOSTS, SRV_URI, UNREADABLE_URI,
};
use datatab_core::{AccessKind, ConnectionProfile, DbConfig, DbError};
use mongodb::options::{ClientOptions, ConnectionString, HostInfo, ServerAddress};
use mongodb::sync::Client;

use crate::driver::{apply_default_app_name, format_mongo_error};

pub(super) const LOOPBACK: &str = "127.0.0.1";

struct TunnelTarget {
    host: String,
    port: u16,
    connection_string: ConnectionString,
}

enum UriRefusal {
    Unreadable,
    Unsupported(&'static str),
}

fn tunnel_target(uri: &str) -> Result<TunnelTarget, UriRefusal> {
    if uri.starts_with("mongodb+srv://") {
        return Err(UriRefusal::Unsupported(SRV_URI));
    }

    let connection_string = ConnectionString::parse(uri).map_err(|_| UriRefusal::Unreadable)?;
    let HostInfo::HostIdentifiers(hosts) = &connection_string.host_info else {
        return Err(UriRefusal::Unsupported(SRV_URI));
    };
    let [address] = hosts.as_slice() else {
        return Err(UriRefusal::Unsupported(SEVERAL_HOSTS));
    };
    let ServerAddress::Tcp { host, port } = address else {
        return Err(UriRefusal::Unsupported(LOCAL_SOCKET));
    };
    if connection_string.load_balanced == Some(true) {
        return Err(UriRefusal::Unsupported(LOAD_BALANCED));
    }

    Ok(TunnelTarget {
        host: host.clone(),
        port: port.unwrap_or(27017),
        connection_string,
    })
}

fn point_at_tunnel(options: &mut ClientOptions, local_port: u16) {
    options.hosts = vec![ServerAddress::Tcp {
        host: LOOPBACK.to_string(),
        port: Some(local_port),
    }];
    // Replica-set discovery could otherwise dial member addresses outside the tunnel.
    options.direct_connection = Some(true);
}

pub(super) fn has_saved_ssh(profile: &ConnectionProfile) -> bool {
    matches!(profile.access_kind, Some(AccessKind::Ssh { .. }))
        || matches!(
            profile.config,
            DbConfig::MongoDB {
                ssh_tunnel_profile_id: Some(_),
                ..
            }
        )
}

pub(super) fn validate_profile(profile: &ConnectionProfile) -> Result<(), DbError> {
    let DbConfig::MongoDB {
        use_uri: true,
        uri: Some(uri),
        ssh_tunnel,
        ..
    } = &profile.config
    else {
        return Ok(());
    };
    if (ssh_tunnel.is_some() || has_saved_ssh(profile))
        && let Err(UriRefusal::Unsupported(message)) = tunnel_target(uri)
    {
        return Err(DbError::InvalidProfile(message.to_string()));
    }
    // A stored URI may only become readable after value resolution.
    Ok(())
}

pub(super) fn connect<T>(
    uri: &str,
    open_tunnel: impl FnOnce(&str, u16) -> Result<(u16, T), DbError>,
) -> Result<(Client, T), DbError> {
    let target = tunnel_target(uri).map_err(|err| {
        let message = match err {
            UriRefusal::Unreadable => UNREADABLE_URI,
            UriRefusal::Unsupported(message) => message,
        };
        DbError::InvalidProfile(message.to_string())
    })?;
    let mut options = ClientOptions::parse(target.connection_string)
        .run()
        .map_err(|_| DbError::InvalidProfile(UNREADABLE_URI.to_string()))?;

    let (local_port, tunnel) = open_tunnel(&target.host, target.port)?;
    point_at_tunnel(&mut options, local_port);
    apply_default_app_name(&mut options);

    let client = Client::with_options(options)
        .map_err(|err| format_mongo_error(&err, LOOPBACK, local_port))?;
    client
        .list_database_names()
        .run()
        .map_err(|err| format_mongo_error(&err, LOOPBACK, local_port))?;
    Ok((client, tunnel))
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;
    use std::net::TcpListener;

    use datatab_core::{DbDriver, FormValues, SshTunnelConfig};
    use uuid::Uuid;

    use super::*;
    use crate::MongoDriver;
    use crate::driver::inject_credentials_into_uri;

    const SRV: &str = "mongodb+srv://sample-user:sample-pass@db.invalid/appdb";
    const MULTI_HOST: &str = "mongodb://sample-user:sample-pass@db.invalid,peer.invalid/appdb";
    const LOAD_BALANCED_INPUT: &str =
        "mongodb://sample-user:sample-pass@db.invalid/?loadBalanced=true";
    #[cfg(unix)]
    const UNIX_SOCKET: &str = "mongodb://sample-user:sample-pass@%2Ftmp%2Fdb.invalid.sock/appdb";

    fn uri_profile(uri: &str) -> ConnectionProfile {
        let values = FormValues::from([
            ("use_uri".into(), "true".into()),
            ("uri".into(), uri.into()),
        ]);
        ConnectionProfile::new(
            "MongoDB test",
            MongoDriver::new().build_config(&values).unwrap(),
        )
    }

    fn set_inline_ssh(profile: &mut ConnectionProfile) {
        let DbConfig::MongoDB { ssh_tunnel, .. } = &mut profile.config else {
            panic!("expected MongoDB config");
        };
        *ssh_tunnel = Some(SshTunnelConfig {
            host: "ssh.invalid".to_string(),
            port: 22,
            user: "ssh-test".to_string(),
            auth_method: Default::default(),
            ssh_config_host: None,
        });
    }

    #[test]
    fn uri_tunnel_preserves_options_and_injected_password() {
        let base_uri =
            "mongodb://app@127.0.0.1:27017/appdb?authSource=admin&tls=true&appName=Example";
        for password in ["sample-pass", "sample@:/?#%"] {
            let uri = inject_credentials_into_uri(base_uri, None, Some(password));
            let target = tunnel_target(&uri).ok().expect("expected a TCP target");
            assert_eq!((target.host.as_str(), target.port), (LOOPBACK, 27017));
            let mut options = ClientOptions::parse(target.connection_string)
                .run()
                .unwrap();
            point_at_tunnel(&mut options, 31999);

            assert_eq!(
                options.hosts,
                [ServerAddress::Tcp {
                    host: LOOPBACK.to_string(),
                    port: Some(31999),
                }]
            );
            assert_eq!(options.direct_connection, Some(true));
            assert_eq!(options.default_database.as_deref(), Some("appdb"));
            assert_eq!(options.app_name.as_deref(), Some("Example"));
            assert!(matches!(
                options.tls,
                Some(mongodb::options::Tls::Enabled(_))
            ));
            let credential = options.credential.unwrap();
            assert_eq!(credential.username.as_deref(), Some("app"));
            assert!(credential.password.as_deref() == Some(password));
            assert_eq!(credential.source.as_deref(), Some("admin"));
        }
    }

    #[test]
    fn uri_tunnel_parses_ipv6_and_default_port_and_forces_direct_connection() {
        for (uri, host, port) in [
            (
                "mongodb://[::1]:27999/?directConnection=false",
                "::1",
                27999,
            ),
            (
                "mongodb://db.invalid/?directConnection=false",
                "db.invalid",
                27017,
            ),
        ] {
            let target = tunnel_target(uri).ok().expect("expected a TCP target");
            assert_eq!((target.host.as_str(), target.port), (host, port));
            let mut options = ClientOptions::parse(target.connection_string)
                .run()
                .unwrap();
            assert_eq!(options.direct_connection, Some(false));
            point_at_tunnel(&mut options, 31999);
            assert_eq!(options.direct_connection, Some(true));
        }
    }

    #[test]
    fn uri_tunnel_refusals_are_fixed_and_precede_the_opener() {
        let cases = [
            (
                SRV,
                "The hosts behind a mongodb+srv:// URI cannot go through the SSH tunnel, so DataTab stops to keep your password and data inside it. Use a mongodb:// URI with one host, or turn SSH off for this connection to connect directly. A later version will support this.",
            ),
            (MULTI_HOST, SEVERAL_HOSTS),
            (LOAD_BALANCED_INPUT, LOAD_BALANCED),
            (
                "mongodb://sample-user:sample-pass@db.invalid:bad",
                UNREADABLE_URI,
            ),
            #[cfg(unix)]
            (UNIX_SOCKET, LOCAL_SOCKET),
        ];
        for (uri, expected) in cases {
            let result = connect::<()>(uri, |_, _| panic!("refused URI reached the opener"));
            let Err(DbError::InvalidProfile(message)) = result else {
                panic!("expected an invalid profile error");
            };
            assert_eq!(message, expected);
            for private in [
                uri,
                "sample-user",
                "sample-pass",
                "db.invalid",
                "peer.invalid",
            ] {
                assert!(!message.contains(private));
            }
        }
    }

    #[test]
    fn validate_profile_checks_uri_only_when_ssh_is_enabled() {
        let driver = MongoDriver::new();
        for uri in [
            SRV,
            MULTI_HOST,
            LOAD_BALANCED_INPUT,
            #[cfg(unix)]
            UNIX_SOCKET,
        ] {
            let mut profile = uri_profile(uri);
            assert!(driver.validate_profile(&profile).is_ok());

            profile.access_kind = Some(AccessKind::Ssh {
                ssh_tunnel_profile_id: Uuid::nil(),
            });
            assert!(matches!(
                driver.validate_profile(&profile),
                Err(DbError::InvalidProfile(_))
            ));
            profile.access_kind = None;

            let DbConfig::MongoDB {
                ssh_tunnel_profile_id,
                ..
            } = &mut profile.config
            else {
                panic!("expected MongoDB config");
            };
            *ssh_tunnel_profile_id = Some(Uuid::nil());
            assert!(matches!(
                driver.validate_profile(&profile),
                Err(DbError::InvalidProfile(_))
            ));

            let mut profile = uri_profile(uri);
            set_inline_ssh(&mut profile);
            assert!(matches!(
                driver.validate_profile(&profile),
                Err(DbError::InvalidProfile(_))
            ));
        }

        let mut profile = uri_profile("unresolved-value");
        set_inline_ssh(&mut profile);
        assert!(driver.validate_profile(&profile).is_ok());
        let DbConfig::MongoDB { uri, .. } = &mut profile.config else {
            panic!("expected MongoDB config");
        };
        *uri = None;
        assert!(driver.validate_profile(&profile).is_ok());
    }

    #[test]
    fn uri_tunnel_saved_profile_never_dials_directly() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let uri = format!("mongodb://127.0.0.1:{port}/?serverSelectionTimeoutMS=200");
        let driver = MongoDriver::new();

        for access_kind in [true, false] {
            let mut profile = uri_profile(&uri);
            if access_kind {
                profile.access_kind = Some(AccessKind::Ssh {
                    ssh_tunnel_profile_id: Uuid::nil(),
                });
            } else if let DbConfig::MongoDB {
                ssh_tunnel_profile_id,
                ..
            } = &mut profile.config
            {
                *ssh_tunnel_profile_id = Some(Uuid::nil());
            }

            let result = driver.connect_with_secrets(&profile, None, None);
            assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
            assert!(matches!(result, Err(DbError::InvalidProfile(_))));
        }
    }

    #[test]
    fn uri_tunnel_client_connects_to_the_openers_listener() {
        let listener = TcpListener::bind((LOOPBACK, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let local_port = listener.local_addr().unwrap().port();
        let uri = "mongodb://db.invalid:27999/?serverSelectionTimeoutMS=750";
        let result = connect(uri, |host, port| {
            assert_eq!((host, port), ("db.invalid", 27999));
            Ok((local_port, listener.try_clone().unwrap()))
        });

        // The listener accepts TCP only, so the MongoDB handshake cannot complete.
        assert!(matches!(result, Err(DbError::ConnectionFailed(_))));
        assert!(
            listener.accept().is_ok(),
            "MongoDB never dialed the tunnel port"
        );
    }
}
