//! A server's host key, read by a connection that stops after the key exchange (docs/spec.md,
//! Milestone 11, "Host keys of other programs"): `penssh ssh` with an ssh older than 8.5, which
//! cannot run `KnownHostsCommand`, has PenSSH check the key before ssh starts. Nothing is sent
//! after the key exchange: no login, no channel.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client;
use russh::keys::PublicKeyOrCertificate;
use russh::keys::ssh_key::PublicKey;

use crate::errors;

/// How long the connection and key exchange may take.
pub const KEY_TIME: Duration = Duration::from_secs(15);

/// The handler that keeps the server's key and refuses it, which ends the connection.
struct KeyCatcher {
    key: Arc<Mutex<Option<PublicKey>>>,
}

impl client::Handler for KeyCatcher {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        if let Ok(mut slot) = self.key.lock() {
            *slot = Some(server_public_key.public_key());
        }
        Ok(false)
    }
}

/// Connects to a server and reads its host key.
///
/// @param host the host name or address.
/// @param port the port.
/// @param time how long it may take.
/// @return the key, or why it could not be read.
pub async fn read(host: &str, port: u16, time: Duration) -> Result<PublicKey, String> {
    let key = Arc::new(Mutex::new(None));
    let catcher = KeyCatcher { key: key.clone() };
    let config = Arc::new(client::Config::default());
    let result = tokio::time::timeout(time, client::connect(config, (host, port), catcher)).await;
    let caught = key.lock().ok().and_then(|mut slot| slot.take());
    match (caught, result) {
        (Some(key), _) => Ok(key),
        (None, Err(_)) => Err(errors::TIMED_OUT.to_owned()),
        (None, Ok(Err(error))) => Err(errors::ssh_text(&error)),
        (None, Ok(Ok(_))) => Err("The server sent no host key.".to_owned()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{KEY_TIME, read};
    use russh::keys::ssh_key::PrivateKey;
    use russh::server;
    use std::sync::Arc;

    /// A server that only does the key exchange.
    struct KeyOnly;

    impl server::Handler for KeyOnly {
        type Error = russh::Error;
    }

    /// Serves SSH on a local port with a host key, for as long as the runtime runs.
    ///
    /// @param key the host key.
    /// @return the port.
    pub(crate) async fn serve(key: PrivateKey) -> u16 {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let config = Arc::new(server::Config {
            keys: vec![key],
            ..server::Config::default()
        });
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let config = config.clone();
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, socket, KeyOnly).await {
                        let _ = session.await;
                    }
                });
            }
        });
        port
    }

    #[test]
    fn the_key_of_a_server_is_read_and_a_closed_port_says_why() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let host_key =
                PrivateKey::from_openssh(crate::agent::keys::tests::ED25519_PLAIN).unwrap();
            let port = serve(host_key.clone()).await;
            let read_key = read("127.0.0.1", port, KEY_TIME).await.unwrap();
            assert_eq!(read_key.key_data(), host_key.public_key().key_data());

            // A port nobody listens on.
            let closed = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                .await
                .unwrap();
            let closed_port = closed.local_addr().unwrap().port();
            drop(closed);
            let error = read("127.0.0.1", closed_port, KEY_TIME).await.unwrap_err();
            assert!(!error.is_empty());
        });
    }
}
