//! Fixed text for refusals to connect through an SSH tunnel.

pub const SEVERAL_HOSTS: &str = "The other hosts or ports in this URI cannot go through the SSH tunnel, so DataTab stops to keep your password and data inside it. Name one host and one port, or turn SSH off for this connection to connect directly. A later version will support this.";
pub const SRV_URI: &str = "The hosts behind a mongodb+srv:// URI cannot go through the SSH tunnel, so DataTab stops to keep your password and data inside it. Use a mongodb:// URI with one host, or turn SSH off for this connection to connect directly. A later version will support this.";
pub const LOAD_BALANCED: &str = "A load-balanced connection cannot go through the SSH tunnel, so DataTab stops to keep your password and data inside it. Remove loadBalanced and name one host, or turn SSH off for this connection to connect directly. A later version will support this.";
pub const CLUSTER_OR_SENTINEL: &str = "The other nodes of a Redis Cluster or Sentinel cannot go through the SSH tunnel, so DataTab stops to keep your password and data inside it. Connect to a standalone server, or turn SSH off for this connection to connect directly. A later version will support this.";
pub const NAMED_INSTANCE: &str = "Looking up a SQL Server named instance cannot go through the SSH tunnel, so DataTab stops. Use the instance's TCP port instead of its name, or turn SSH off for this connection to connect directly.";
pub const LOCAL_SOCKET: &str = "A local socket path cannot go through the SSH tunnel, so DataTab stops. Use a host name and port, or turn SSH off for this connection to use the socket.";
pub const NO_HOST: &str = "This URI names no host, so there is nothing to send through the SSH tunnel. Add a host name or address, or turn SSH off for this connection.";
pub const BAD_HOST: &str = "The host in this URI is not a plain host name or IP address, so DataTab cannot send it through the SSH tunnel. Correct the host, or turn SSH off for this connection.";
pub const UNREADABLE_URI: &str = "DataTab cannot read this URI, so it cannot send the connection through the SSH tunnel and will not connect around it. Check the URI, or turn SSH off for this connection.";
pub const TUNNEL_NOT_OPENED: &str = "The saved SSH tunnel was not opened, so DataTab will not connect around it. Open the connection again, or turn SSH off for this connection to connect directly.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_refusal_messages_name_the_tunnel_and_exclude_connection_uris() {
        for message in [
            SEVERAL_HOSTS,
            SRV_URI,
            LOAD_BALANCED,
            CLUSTER_OR_SENTINEL,
            NAMED_INSTANCE,
            LOCAL_SOCKET,
            NO_HOST,
            BAD_HOST,
            UNREADABLE_URI,
            TUNNEL_NOT_OPENED,
        ] {
            assert!(message.contains("SSH tunnel"), "{message}");
            for word in message
                .split_whitespace()
                .filter(|word| word.contains("://"))
            {
                assert!(matches!(word, "mongodb+srv://" | "mongodb://"), "{message}");
            }
        }
    }
}
