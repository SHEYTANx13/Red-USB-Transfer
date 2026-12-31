//! Shared engine state: identity, selected interface, trust set, and the
//! network service (TLS listener + interface-scoped discovery announcements).

use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::sync::Arc;

use tokio::sync::{watch, RwLock};

use crate::discovery::{open_discovery_socket, Announcement, DISCOVERY_GROUP, DISCOVERY_PORT};
use crate::identity::DeviceIdentity;
use crate::transport::bind_listener;

pub struct EngineState {
    identity: RwLock<Option<Arc<DeviceIdentity>>>,
    interface: RwLock<(i64, String)>,
    trusted: RwLock<HashSet<String>>,
    listener_stop: RwLock<Option<watch::Sender<bool>>>,
    listening: RwLock<bool>,
    port: RwLock<u16>,
}

impl EngineState {
    pub fn new() -> Self {
        Self {
            identity: RwLock::new(None),
            interface: RwLock::new((0, String::new())),
            trusted: RwLock::new(HashSet::new()),
            listener_stop: RwLock::new(None),
            listening: RwLock::new(false),
            port: RwLock::new(0),
        }
    }

    pub async fn set_identity(&self, id: Arc<DeviceIdentity>) {
        *self.identity.write().await = Some(id);
    }

    pub async fn fingerprint(&self) -> String {
        self.identity
            .read()
            .await
            .as_ref()
            .map(|i| i.fingerprint.clone())
            .unwrap_or_default()
    }

    pub async fn set_interface(&self, if_index: i64, local_ip: String) {
        *self.interface.write().await = (if_index, local_ip);
    }

    pub async fn trust_peer(&self, fingerprint: &str) {
        self.trusted
            .write()
            .await
            .insert(fingerprint.to_lowercase());
    }

    pub async fn untrust_peer(&self, fingerprint: &str) {
        self.trusted
            .write()
            .await
            .remove(&fingerprint.to_lowercase());
    }

    pub async fn has_peer_session(&self, fingerprint: &str) -> bool {
        // A session exists when a peer with this fingerprint is trusted and
        // the service on the selected interface is listening. Session-level
        // tracking of connected peers lands with the two-PC milestone.
        self.trusted
            .read()
            .await
            .contains(&fingerprint.to_lowercase())
            && *self.listening.read().await
    }

    pub async fn status(&self) -> Status {
        Status {
            listening: *self.listening.read().await,
            port: *self.port.read().await,
            if_index: self.interface.read().await.0,
        }
    }

    /// Bind the TLS listener + discovery announcer on the selected interface
    /// only. Fails closed without an identity or selected address.
    pub async fn start_service(&self) -> Result<u16, String> {
        let id = self
            .identity
            .read()
            .await
            .clone()
            .ok_or("no identity loaded (set_identity required)")?;
        let (_if_index, ip) = self.interface.read().await.clone();
        let local: Ipv4Addr = ip
            .parse()
            .map_err(|_| format!("no usable interface address selected ({ip:?})"))?;

        let trusted = Arc::new(tokio::sync::RwLock::new(self.trusted.read().await.clone()));
        let is_paired: Arc<dyn Fn(&str) -> bool + Send + Sync> = Arc::new(move |fp| {
            trusted
                .try_read()
                .map(|t| t.contains(&fp.to_lowercase()))
                .unwrap_or(false)
        });
        let server_cfg = Arc::new(id.server_config(is_paired).map_err(|e| e.to_string())?);

        let std_listener = bind_listener(local, 0).map_err(|e| format!("bind {local}: {e}"))?;
        let port = std_listener.local_addr().map_err(|e| e.to_string())?.port();
        let listener =
            tokio::net::TcpListener::from_std(std_listener).map_err(|e| e.to_string())?;

        let (stop_tx, stop_rx) = watch::channel(false);
        *self.listener_stop.write().await = Some(stop_tx);
        *self.listening.write().await = true;
        *self.port.write().await = port;

        // Discovery announcer: multicast scoped to the selected interface.
        let ann = Announcement {
            wire_version: 1,
            fingerprint: id.fingerprint.clone(),
            device_name: String::new(), // display name provided via set_identity metadata
            tcp_port: port,
            nonce: rand_nonce(),
        };
        tokio::spawn(async move {
            let sock = match open_discovery_socket(local) {
                Ok(s) => s,
                Err(e) => {
                    tracing::debug!(%e, "discovery socket unavailable on this interface");
                    return;
                }
            };
            let wire = crate::discovery::encode_announcement(&ann);
            let target = std::net::SocketAddr::from((DISCOVERY_GROUP, DISCOVERY_PORT));
            let mut ticker = tokio::time::interval(std::time::Duration::from_millis(1500));
            loop {
                ticker.tick().await;
                let _ = sock.send_to(&wire, target).await;
            }
        });

        // TLS accept loop (unpaired peers are refused by the verifier).
        tokio::spawn(async move {
            let mut stop = stop_rx;
            loop {
                tokio::select! {
                    _ = stop.changed() => { if *stop.borrow() { break; } }
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((sock, peer)) => {
                                let cfg = server_cfg.clone();
                                tokio::spawn(async move {
                                    let tls = tokio_rustls::TlsAcceptor::from(cfg)
                                        .accept(sock)
                                        .await;
                                    if let Err(e) = tls {
                                        tracing::debug!(%e, %peer, "tls handshake refused");
                                    }
                                    // Authenticated session handling (peer_seen
                                    // events, transfer scheduling) lands with
                                    // the two-PC integration milestone.
                                });
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
        });
        Ok(port)
    }

    pub async fn stop_service(&self) {
        if let Some(tx) = self.listener_stop.write().await.take() {
            let _ = tx.send(true);
        }
        *self.listening.write().await = false;
        *self.port.write().await = 0;
    }
}

pub struct Status {
    pub listening: bool,
    pub port: u16,
    pub if_index: i64,
}

fn rand_nonce() -> u64 {
    use ring::rand::{SecureRandom, SystemRandom};
    let rng = SystemRandom::new();
    let mut b = [0u8; 8];
    let _ = rng.fill(&mut b);
    u64::from_le_bytes(b)
}
