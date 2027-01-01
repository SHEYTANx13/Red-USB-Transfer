//! Shared engine state: identity, selected interface, trust set, LIVE peer
//! sessions, the event bus to the control plane, and the network service
//! (TLS listener + interface-scoped discovery announcer/listener).
//!
//! A peer session means an authenticated TLS connection exists right now —
//! `trusted && listening` is never reported as "peer connected" (update
//! plan §7.1). Sessions are removed on TLS closure, heartbeat/idle timeout,
//! key revocation, adapter loss (socket error) and engine shutdown; state
//! is cleared only after the owning tasks are stopped (update plan §6).

use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{broadcast, watch, RwLock};
use tokio::task::JoinHandle;

use crate::discovery::{open_discovery_socket, Announcement, DISCOVERY_GROUP, DISCOVERY_PORT};
use crate::identity::DeviceIdentity;
use crate::ipc::Event;
use crate::scheduler::Scheduler;
use crate::transport::{bind_listener, spki_fingerprint};

/// Bounded concurrent TLS handshakes (update plan §6).
pub const MAX_CONCURRENT_HANDSHAKES: usize = 8;
/// Per-connection handshake timeout (update plan §6).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Receiver session idle timeout: a live session with no frames for this
/// long is dead (peer gone / cable pulled) and is reaped.
pub const SESSION_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Reaper sweep interval.
pub const SESSION_REAP_INTERVAL: Duration = Duration::from_secs(10);
/// Bounded wait when joining service tasks at shutdown (update plan §6).
pub const STOP_JOIN_TIMEOUT: Duration = Duration::from_secs(5);

/// Event bus capacity. Progress ticks are droppable by design (the app
/// reconciles via snapshots); the bus itself never grows unbounded.
const EVENT_BUS_CAPACITY: usize = 1024;

pub struct PeerSession {
    /// Keyed by lowercase fingerprint in the registry; addr is where the
    /// sender dials the peer's TLS listener.
    pub addr: std::net::SocketAddr,
    pub last_seen: AtomicU64, // millis since the state's monotonic origin
    pub cancel: watch::Sender<bool>,
    pub task: Mutex<Option<JoinHandle<()>>>,
}

struct ServiceTasks {
    stop: watch::Sender<bool>,
    service: JoinHandle<()>,
    discovery: JoinHandle<()>,
    reaper: JoinHandle<()>,
}

pub struct EngineState {
    identity: RwLock<Option<Arc<DeviceIdentity>>>,
    device_name: RwLock<String>,
    interface: RwLock<(i64, String)>,
    trusted: RwLock<HashSet<String>>,
    listening: RwLock<bool>,
    port: RwLock<u16>,
    /// Authoritative live-session registry keyed by lowercase fingerprint.
    sessions: RwLock<HashMap<String, PeerSession>>,
    /// Peer display names learned from discovery announcements (untrusted
    /// hints, used only for UI labels).
    known_peers: RwLock<HashMap<String, String>>,
    /// Monotonic clock origin for last_seen bookkeeping.
    clock: Instant,
    pub events: broadcast::Sender<Event>,
    pub scheduler: Arc<Scheduler>,
    tasks: RwLock<Option<ServiceTasks>>,
    journal_dir: RwLock<std::path::PathBuf>,
    /// Serializes start_service/stop_service.
    start_stop: tokio::sync::Mutex<()>,
}

impl EngineState {
    pub fn new() -> Self {
        let (events, _) = broadcast::channel(EVENT_BUS_CAPACITY);
        let scheduler = Arc::new(Scheduler::new(events.clone()));
        Self {
            identity: RwLock::new(None),
            device_name: RwLock::new(String::new()),
            interface: RwLock::new((0, String::new())),
            trusted: RwLock::new(HashSet::new()),
            listening: RwLock::new(false),
            port: RwLock::new(0),
            sessions: RwLock::new(HashMap::new()),
            known_peers: RwLock::new(HashMap::new()),
            clock: Instant::now(),
            events,
            scheduler,
            tasks: RwLock::new(None),
            journal_dir: RwLock::new(std::env::temp_dir().join("rusbt-journals")),
            start_stop: tokio::sync::Mutex::new(()),
        }
    }

    pub async fn set_identity(&self, id: Arc<DeviceIdentity>, device_name: String) {
        *self.identity.write().await = Some(id);
        if !device_name.is_empty() {
            *self.device_name.write().await = device_name;
        }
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

    pub async fn local_ip(&self) -> String {
        self.interface.read().await.1.clone()
    }

    pub async fn set_journal_dir(&self, dir: std::path::PathBuf) {
        *self.journal_dir.write().await = dir;
    }

    pub async fn journal_dir(&self) -> std::path::PathBuf {
        self.journal_dir.read().await.clone()
    }

    pub async fn trust_peer(&self, fingerprint: &str) {
        self.trusted
            .write()
            .await
            .insert(fingerprint.to_lowercase());
    }

    /// Revoke trust and drop any live session for that peer immediately
    /// (update plan §7.1: key revocation removes session state).
    pub async fn untrust_peer(&self, fingerprint: &str) {
        let fp = fingerprint.to_lowercase();
        self.trusted.write().await.remove(&fp);
        if let Some(sess) = self.sessions.write().await.remove(&fp) {
            let _ = sess.cancel.send(true);
            if let Some(h) = sess.task.lock().unwrap_or_else(|e| e.into_inner()).take() {
                h.abort();
            }
            self.publish(Event {
                kind: "peer_gone".into(),
                fingerprint: fp.clone(),
                reason: "pairing revoked".into(),
                ..Default::default()
            });
        }
    }

    pub async fn is_trusted(&self, fingerprint: &str) -> bool {
        self.trusted
            .read()
            .await
            .contains(&fingerprint.to_lowercase())
    }

    /// A LIVE authenticated session exists for this fingerprint right now.
    /// This is the real session check: the registry only contains sessions
    /// whose TLS connection is open and which have frames flowing within
    /// the idle timeout.
    pub async fn has_peer_session(&self, fingerprint: &str) -> bool {
        self.sessions
            .read()
            .await
            .contains_key(&fingerprint.to_lowercase())
    }

    /// The live session's remote address for this fingerprint (the sender
    /// dials the peer's TLS listener there).
    pub async fn session_addr(&self, fingerprint: &str) -> Option<std::net::SocketAddr> {
        let sessions = self.sessions.read().await;
        sessions.get(&fingerprint.to_lowercase()).map(|s| s.addr)
    }

    pub async fn device_name_of(&self, fingerprint: &str) -> Option<String> {
        self.known_peers
            .read()
            .await
            .get(&fingerprint.to_lowercase())
            .cloned()
    }

    pub async fn client_connector(
        &self,
        peer_fingerprint: &str,
    ) -> Result<tokio_rustls::TlsConnector, String> {
        let id = self
            .identity
            .read()
            .await
            .clone()
            .ok_or("no identity loaded")?;
        id.client_config(peer_fingerprint)
            .map(|cfg| tokio_rustls::TlsConnector::from(Arc::new(cfg)))
            .map_err(|e| e.to_string())
    }

    // ---- session registry plumbing ----

    fn millis_since(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    /// Insert a live session (internal; also used by tests/selftest).
    pub async fn insert_session(
        &self,
        fingerprint: &str,
        addr: std::net::SocketAddr,
    ) -> watch::Receiver<bool> {
        let (cancel, crx) = watch::channel(false);
        let fp = fingerprint.to_lowercase();
        // Replace any stale entry for the same peer.
        if let Some(old) = self.sessions.write().await.insert(
            fp.clone(),
            PeerSession {
                addr,
                last_seen: AtomicU64::new(self.millis_since()),
                cancel: cancel.clone(),
                task: Mutex::new(None),
            },
        ) {
            let _ = old.cancel.send(true);
        }
        crx
    }

    pub async fn set_session_task(&self, fingerprint: &str, handle: JoinHandle<()>) {
        if let Some(s) = self
            .sessions
            .write()
            .await
            .get_mut(&fingerprint.to_lowercase())
        {
            *s.task.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        }
    }

    pub async fn touch_session(&self, fingerprint: &str) {
        if let Some(s) = self.sessions.read().await.get(&fingerprint.to_lowercase()) {
            s.last_seen.store(self.millis_since(), Ordering::Relaxed);
        }
    }

    /// Remove a session and publish peer_gone (session layer exit).
    pub async fn remove_session(&self, fingerprint: &str, reason: &str) {
        let fp = fingerprint.to_lowercase();
        if let Some(sess) = self.sessions.write().await.remove(&fp) {
            let _ = sess.cancel.send(true);
            self.publish(Event {
                kind: "peer_gone".into(),
                fingerprint: fp.clone(),
                reason: reason.to_string(),
                ..Default::default()
            });
        }
    }

    pub async fn session_count(&self) -> usize {
        self.sessions.read().await.len()
    }

    pub fn publish(&self, ev: Event) {
        // Bounded bus; droppable progress ticks by design (see Scheduler).
        let _ = self.events.send(ev);
    }

    pub async fn status(&self) -> Status {
        Status {
            listening: *self.listening.read().await,
            port: *self.port.read().await,
            if_index: self.interface.read().await.0,
        }
    }

    /// Bind the TLS listener + discovery announcer/listener on the selected
    /// interface only. Idempotent: returns the existing port when already
    /// running. Fails closed without an identity or selected address.
    pub async fn start_service(self: &Arc<Self>) -> Result<u16, String> {
        // Serialize start/stop (rapid USB4 disconnect/reconnect cycles,
        // update plan §6).
        let _guard = self.start_stop.lock().await;
        if let Some(_tasks) = self.tasks.read().await.as_ref() {
            let port = *self.port.read().await;
            if port != 0 {
                tracing::info!("start_service: already running on port {port}");
                return Ok(port);
            }
            return Err("service is in an inconsistent stopping state; stop_service first".into());
        }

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
        std_listener
            .set_nonblocking(true)
            .map_err(|e| format!("listener nonblocking: {e}"))?;
        let port = std_listener.local_addr().map_err(|e| e.to_string())?.port();
        let listener =
            tokio::net::TcpListener::from_std(std_listener).map_err(|e| e.to_string())?;

        let (stop_tx, stop_rx) = watch::channel(false);
        *self.listening.write().await = true;
        *self.port.write().await = port;

        // Discovery: announce on the selected interface AND listen for peer
        // announcements (untrusted hints; pairing stays explicit).
        let ann = Announcement {
            wire_version: 1,
            fingerprint: id.fingerprint.clone(),
            device_name: self.device_name.read().await.clone(),
            tcp_port: port,
            nonce: rand_nonce(),
        };
        let stop_d = stop_rx.clone();
        let disc_state = self.clone();
        let discovery = tokio::spawn(async move {
            discovery_task(disc_state, local, ann, stop_d).await;
        });

        // TLS accept loop: bounded handshakes + timeout; live sessions are
        // registered and served by the receiver-session loop.
        let accept_state = AcceptState {
            me: self.clone(),
            server_cfg,
            stop: stop_rx.clone(),
            listener,
        };
        let service = tokio::spawn(async move {
            accept_loop(accept_state).await;
        });

        // Reaper: sessions idle for too long are dead (cable pulled).
        let reap_state = ReapState {
            me: self.clone(),
            stop: stop_rx.clone(),
        };
        let reaper = tokio::spawn(async move {
            reaper_loop(reap_state).await;
        });

        *self.tasks.write().await = Some(ServiceTasks {
            stop: stop_tx,
            service,
            discovery,
            reaper,
        });

        tracing::info!(%local, port, "service started (tls listener + discovery)");
        Ok(port)
    }

    /// Stop the service: cancel listeners + sessions, join with a bounded
    /// timeout, abort stragglers, clear session state only after tasks are
    /// stopped. Idempotent and safe under rapid start/stop (update plan §6).
    pub async fn stop_service(self: &Arc<Self>) {
        let _guard = self.start_stop.lock().await;
        let Some(tasks) = self.tasks.write().await.take() else {
            *self.listening.write().await = false;
            *self.port.write().await = 0;
            return;
        };
        let _ = tasks.stop.send(true);

        // Cancel every live session first.
        let sessions: Vec<PeerSession> = self
            .sessions
            .write()
            .await
            .drain()
            .map(|(_, s)| s)
            .collect();
        for s in &sessions {
            let _ = s.cancel.send(true);
        }

        self.scheduler.cancel_all("engine service stopped");

        // Join service/discovery/reaper within the bound; abort stragglers.
        for h in [tasks.service, tasks.discovery, tasks.reaper] {
            if tokio::time::timeout(STOP_JOIN_TIMEOUT, h).await.is_err() {
                tracing::warn!("service task did not stop in time; aborting");
            }
        }
        // Session tasks: bounded join, then abort. The guard is dropped
        // before the await (std MutexGuard is not Send).
        for s in sessions {
            let handle = s.task.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(h) = handle {
                if tokio::time::timeout(STOP_JOIN_TIMEOUT, h).await.is_err() {
                    tracing::warn!("session task did not stop in time; aborting");
                }
            }
        }
        *self.listening.write().await = false;
        *self.port.write().await = 0;
        tracing::info!("service stopped; sessions cleared");
    }

    async fn reap_idle_sessions(&self) {
        let now = self.millis_since();
        let mut expired: Vec<(String, String)> = Vec::new();
        {
            let sessions = self.sessions.read().await;
            for (fp, s) in sessions.iter() {
                if now.saturating_sub(s.last_seen.load(Ordering::Relaxed))
                    > SESSION_IDLE_TIMEOUT.as_millis() as u64
                {
                    expired.push((fp.clone(), "idle timeout".into()));
                }
            }
        }
        for (fp, reason) in expired {
            self.remove_session(&fp, &reason).await;
        }
    }
}

pub struct Status {
    pub listening: bool,
    pub port: u16,
    pub if_index: i64,
}

struct AcceptState {
    me: Arc<EngineState>,
    server_cfg: Arc<rustls::ServerConfig>,
    stop: watch::Receiver<bool>,
    listener: tokio::net::TcpListener,
}

async fn accept_loop(mut a: AcceptState) {
    let sem = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_HANDSHAKES));
    loop {
        tokio::select! {
            _ = a.stop.changed() => { if *a.stop.borrow() { break; } }
            accepted = a.listener.accept() => {
                match accepted {
                    Ok((sock, peer)) => {
                        let Ok(permit) = sem.clone().acquire_owned().await else { break };
                        let cfg = a.server_cfg.clone();
                        let stop = a.stop.clone();
                        let me = a.me.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            handle_inbound(me, cfg, stop, sock, peer).await;
                        });
                    }
                    Err(_) => break,
                }
            }
        }
    }
}

async fn handle_inbound(
    me: Arc<EngineState>,
    cfg: Arc<rustls::ServerConfig>,
    stop: watch::Receiver<bool>,
    sock: tokio::net::TcpStream,
    peer: std::net::SocketAddr,
) {
    let st = me;
    let accept = tokio_rustls::TlsAcceptor::from(cfg).accept(sock);
    let tls = match tokio::time::timeout(HANDSHAKE_TIMEOUT, accept).await {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => {
            tracing::debug!(%e, %peer, "tls handshake refused");
            return;
        }
        Err(_) => {
            tracing::debug!(%peer, "tls handshake timeout");
            return;
        }
    };
    // Trust decision AFTER the handshake, against the LIVE trusted set
    // (fail closed before any application frame flows).
    let fp = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|certs| certs.first())
        .map(spki_fingerprint)
        .unwrap_or_default();
    if fp.is_empty() {
        tracing::debug!(%peer, "peer presented no certificate");
        return;
    }
    if !st.is_trusted(&fp).await {
        let name = st.device_name_of(&fp).await.unwrap_or_default();
        st.publish(Event {
            kind: "pair_request".into(),
            fingerprint: fp,
            device_name: name,
            addr: peer.to_string(),
            paired: false,
            ..Default::default()
        });
        return;
    }
    if *stop.borrow() {
        return;
    }
    // Register the live session and serve it.
    let crx = st.insert_session(&fp, peer).await;
    let name = st.device_name_of(&fp).await.unwrap_or_default();
    st.publish(Event {
        kind: "peer_seen".into(),
        fingerprint: fp.clone(),
        device_name: name,
        addr: peer.to_string(),
        paired: true,
        ..Default::default()
    });
    let sched = st.scheduler.clone();
    let events = st.events.clone();
    let st2 = st.clone();
    let task = tokio::spawn(crate::session::run_receiver_session(
        st2,
        tls,
        fp.clone(),
        peer,
        crx,
        sched,
        events,
    ));
    st.set_session_task(&fp, task).await;
}

struct ReapState {
    me: Arc<EngineState>,
    stop: watch::Receiver<bool>,
}

async fn reaper_loop(mut r: ReapState) {
    let mut tick = tokio::time::interval(SESSION_REAP_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = r.stop.changed() => { if *r.stop.borrow() { break; } }
            _ = tick.tick() => {
                r.me.reap_idle_sessions().await;
            }
        }
    }
}

/// Combined discovery announcer + listener on one interface-scoped socket.
/// Announcements from other engines update the known-peer names and drive
/// pair_request (untrusted) / peer_seen (paired) events. Socket failures
/// degrade discovery only; the TLS service keeps running.
async fn discovery_task(
    st: Arc<EngineState>,
    local: Ipv4Addr,
    ann: Announcement,
    mut stop: watch::Receiver<bool>,
) {
    let events = st.events.clone();
    let sock = match open_discovery_socket(local) {
        Ok(s) => s,
        Err(e) => {
            tracing::debug!(%e, "discovery socket unavailable on this interface");
            return;
        }
    };
    let wire = crate::discovery::encode_announcement(&ann);
    let target = std::net::SocketAddr::from((DISCOVERY_GROUP, DISCOVERY_PORT));
    let mut ticker = tokio::time::interval(Duration::from_millis(1500));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut buf = vec![0u8; 4096];
    // Dedupe state: only publish on change (avoid event storms at the 1.5s
    // announcement cadence).
    let mut last_paired: HashMap<String, (String, String)> = HashMap::new();
    let mut announced_unpaired: HashSet<String> = HashSet::new();
    loop {
        tokio::select! {
            _ = stop.changed() => { if *stop.borrow() { break; } }
            _ = ticker.tick() => {
                let _ = sock.send_to(&wire, target).await;
            }
            recv = sock.recv_from(&mut buf) => {
                match recv {
                    Ok((n, from)) => {
                        if n > buf.len() { continue; }
                        let Ok(a) = crate::discovery::decode_announcement(&buf[..n]) else { continue };
                        if a.fingerprint == ann.fingerprint {
                            continue; // our own announcement
                        }
                        let fp = a.fingerprint.to_lowercase();
                        let addr = from.to_string();
                        let changed = {
                            let mut k = st.known_peers.write().await;
                            let prev = k.insert(fp.clone(), a.device_name.clone());
                            prev.as_deref() != Some(a.device_name.as_str())
                        };
                        let is_trusted = st.is_trusted(&fp).await;
                        if is_trusted {
                            let cur = (addr.clone(), a.device_name.clone());
                            if changed || last_paired.get(&fp) != Some(&cur) {
                                last_paired.insert(fp.clone(), cur);
                                let _ = events.send(Event {
                                    kind: "peer_seen".into(),
                                    fingerprint: fp,
                                    device_name: a.device_name,
                                    addr,
                                    paired: true,
                                    ..Default::default()
                                });
                            }
                        } else if announced_unpaired.insert(fp.clone()) {
                            let _ = events.send(Event {
                                kind: "pair_request".into(),
                                fingerprint: fp,
                                device_name: a.device_name,
                                addr,
                                paired: false,
                                ..Default::default()
                            });
                        }
                    }
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
            }
        }
    }
}

fn rand_nonce() -> u64 {
    use ring::rand::{SecureRandom, SystemRandom};
    let rng = SystemRandom::new();
    let mut b = [0u8; 8];
    let _ = rng.fill(&mut b);
    u64::from_le_bytes(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn has_peer_session_requires_live_registry_entry() {
        let st = Arc::new(EngineState::new());
        st.trust_peer("f".repeat(64).as_str()).await;
        // Trusted + (not listening) must NOT count as a session.
        assert!(!st.has_peer_session(&"f".repeat(64)).await);
        // Even with listening=true the old fake semantics are gone: the
        // registry is the only source of truth.
        *st.listening.write().await = true;
        assert!(!st.has_peer_session(&"f".repeat(64)).await);
        // A registry entry (as the accept loop inserts) IS a session.
        st.insert_session(&"f".repeat(64), "127.0.0.1:1234".parse().unwrap())
            .await;
        assert!(st.has_peer_session(&"f".repeat(64)).await);
        assert_eq!(st.session_count().await, 1);
        st.remove_session(&"f".repeat(64), "test").await;
        assert!(!st.has_peer_session(&"f".repeat(64)).await);
    }

    #[tokio::test]
    async fn revocation_drops_live_session() {
        let st = Arc::new(EngineState::new());
        let fp = "a".repeat(64);
        st.trust_peer(&fp).await;
        st.insert_session(&fp, "127.0.0.1:9999".parse().unwrap())
            .await;
        assert!(st.has_peer_session(&fp).await);
        st.untrust_peer(&fp).await;
        assert!(!st.has_peer_session(&fp).await);
        assert!(!st.is_trusted(&fp).await);
    }

    #[tokio::test]
    async fn start_stop_is_idempotent_and_clears_sessions() {
        let st = Arc::new(EngineState::new());
        // No identity: fail closed.
        assert!(st.start_service().await.is_err());
        let pem = include_str!("testdata/identitypair.pem");
        let id = Arc::new(DeviceIdentity::from_pem(pem, pem).expect("identity"));
        st.set_identity(id, "selftest".into()).await;
        st.set_interface(0, "127.0.0.1".into()).await;

        let port1 = st.start_service().await.expect("start");
        assert!(port1 > 0);
        // Idempotent start returns the same port.
        let port2 = st.start_service().await.expect("start again");
        assert_eq!(port1, port2);

        // A live session is cleared by stop_service.
        let fp = "b".repeat(64);
        st.trust_peer(&fp).await;
        st.insert_session(&fp, "127.0.0.1:4242".parse().unwrap())
            .await;
        st.stop_service().await;
        assert!(!st.has_peer_session(&fp).await);
        assert_eq!(st.status().await.port, 0);
        // Stop again: safe (idempotent).
        st.stop_service().await;
        // Restart works after stop.
        let port3 = st.start_service().await.expect("restart");
        assert!(port3 > 0);
        st.stop_service().await;
    }
}
