//! Interface-scoped UDP peer discovery (brief §17.3). Announcements are
//! untrusted hints: they contain no secrets and never grant access; the
//! peer must still complete mutual TLS. Sockets are bound to the selected
//! direct-link address only — never broadcast on every adapter.

use std::net::{Ipv4Addr, SocketAddrV4};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Well-known UDP discovery port (RUSBT-owned, documented in
/// protocol/protocol.md).
pub const DISCOVERY_PORT: u16 = 52749;
/// Site-local multicast group for announcements (interface-scoped).
pub const DISCOVERY_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 0, 97);
/// Magic prefix; mismatched packets are dropped early.
pub const MAGIC: &[u8] = b"RUSBT-D1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Announcement {
    pub wire_version: u16,
    /// 64-char SPKI fingerprint (hex).
    pub fingerprint: String,
    pub device_name: String,
    /// TCP service port for the TLS listener.
    pub tcp_port: u16,
    /// Random per-announcement nonce (loop suppression).
    pub nonce: u64,
}

#[derive(Debug, Error)]
#[allow(dead_code)]
pub enum DiscoveryError {
    #[error("invalid announcement: {0}")]
    Invalid(String),
}

/// Encode an announcement to wire bytes: magic + 4-byte JSON length + JSON.
pub fn encode_announcement(a: &Announcement) -> Vec<u8> {
    let json = serde_json::to_vec(a).expect("announcement serializes");
    let mut out = Vec::with_capacity(MAGIC.len() + 4 + json.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    out
}

/// Decode and validate an announcement. Strict bounds: name ≤ 64 chars,
/// fingerprint exactly 64 hex chars, port != 0.
#[allow(dead_code)]
pub fn decode_announcement(buf: &[u8]) -> Result<Announcement, DiscoveryError> {
    if buf.len() < MAGIC.len() + 4 || &buf[..MAGIC.len()] != MAGIC {
        return Err(DiscoveryError::Invalid("bad magic".into()));
    }
    let len = u32::from_le_bytes(buf[MAGIC.len()..MAGIC.len() + 4].try_into().unwrap()) as usize;
    let rest = &buf[MAGIC.len() + 4..];
    if len > rest.len() || len > 4096 {
        return Err(DiscoveryError::Invalid("bad length".into()));
    }
    let a: Announcement =
        serde_json::from_slice(&rest[..len]).map_err(|e| DiscoveryError::Invalid(e.to_string()))?;
    if a.fingerprint.len() != 64 || !a.fingerprint.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(DiscoveryError::Invalid("bad fingerprint".into()));
    }
    if a.device_name.chars().count() > 64 {
        return Err(DiscoveryError::Invalid("name too long".into()));
    }
    if a.tcp_port == 0 {
        return Err(DiscoveryError::Invalid("port zero".into()));
    }
    Ok(a)
}

/// Multicast socket bound to the given local address (interface pinning by
/// source address; Windows uses the strong host model so the source address
/// selects the interface).
pub fn open_discovery_socket(local_ip: Ipv4Addr) -> std::io::Result<tokio::net::UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    use std::net::SocketAddr;
    let bind = SocketAddr::from(SocketAddrV4::new(local_ip, DISCOVERY_PORT));
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    sock.bind(&bind.into())?;
    // Interface-scoped multicast via IP_MULTICAST_IF (source-address pin).
    sock.set_multicast_if_v4(&local_ip)?;
    sock.join_multicast_v4(&DISCOVERY_GROUP, &local_ip)?;
    sock.set_read_timeout(Some(std::time::Duration::from_millis(500)))?;
    sock.set_nonblocking(true)?;
    let std_sock: std::net::UdpSocket = sock.into();
    tokio::net::UdpSocket::from_std(std_sock)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn announcement_roundtrip() {
        let a = Announcement {
            wire_version: 1,
            fingerprint: "a".repeat(64),
            device_name: "Desk-PC".into(),
            tcp_port: 52750,
            nonce: 1234567890,
        };
        let wire = encode_announcement(&a);
        let back = decode_announcement(&wire).unwrap();
        assert_eq!(back, a);
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode_announcement(b"").is_err());
        assert!(decode_announcement(b"NOTRUSBTxxxx").is_err());
        let a = Announcement {
            wire_version: 1,
            fingerprint: "zz".into(), // invalid
            device_name: "x".into(),
            tcp_port: 1,
            nonce: 1,
        };
        let wire = encode_announcement(&a);
        assert!(decode_announcement(&wire).is_err());
    }

    #[test]
    fn rejects_oversized_and_zero_port() {
        let mut a = Announcement {
            wire_version: 1,
            fingerprint: "b".repeat(64),
            device_name: "x".repeat(100),
            tcp_port: 10,
            nonce: 0,
        };
        assert!(decode_announcement(&encode_announcement(&a)).is_err());
        a.device_name = "ok".into();
        a.tcp_port = 0;
        assert!(decode_announcement(&encode_announcement(&a)).is_err());
    }
}
