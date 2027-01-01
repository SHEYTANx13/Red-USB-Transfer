//! Engine<->app control-plane message schema (mirror of
//! `internal/engine/ipc.go`). JSON Lines over the local control channel
//! (Windows named pipe / unix socket in dev). Control only: never file
//! payloads.

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: i64 = 1;
/// Strict bound for one control frame (matches Go maxFrame).
pub const MAX_FRAME: usize = 4 << 20;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct Request {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_version: String,
    /// Display name for discovery announcements and pair requests.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device_name: String,
    /// Caller-supplied idempotency key: repeating create_transfer with the
    /// same request_id must not create a second job (update plan §7.2).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub request_id: String,
    /// Requested sender chunk window (in-flight chunks, 1-8). The receiver
    /// clamps it via the FileBegin reply; 0 means stop-and-wait (window 1).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub window: u32,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub if_index: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub local_ip: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub peer_fingerprint: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub job_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub direction: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_root: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dest_root: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub chunk_size_mib: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub conflict_policy: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub policy: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bench_mode: String,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub bench_seconds: u32,

    /// set_identity: DPAPI-decrypted device identity delivered by the
    /// parent over the user-scoped control channel; memory only.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub identity_cert_pem: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub identity_key_pem: String,
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct JobInfo {
    pub id: String,
    pub direction: String,
    pub peer_name: String,
    pub bytes_total: u64,
    pub file_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct Event {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proto: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub if_index: i64,
    #[serde(default)]
    pub link_ready: bool,
    #[serde(default)]
    pub listening: bool,
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fingerprint: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub addr: String,
    #[serde(default)]
    pub paired: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<JobInfo>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub job_id: String,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub bytes_total: u64,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub bytes_done: u64,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub bytes_verified: u64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub files_done: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub files_total: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub current_file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bench_result: Option<std::collections::BTreeMap<String, f64>>,
}

fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}
fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

impl Event {
    pub fn new(kind: &str) -> Self {
        Self {
            kind: kind.to_string(),
            ..Default::default()
        }
    }
}

/// Encode one request as a JSON line (no trailing newline added here).
#[allow(dead_code)]
pub fn encode_request(r: &Request) -> Result<Vec<u8>, String> {
    let v = serde_json::to_vec(r).map_err(|e| e.to_string())?;
    if v.len() > MAX_FRAME {
        return Err("request exceeds frame limit".into());
    }
    Ok(v)
}

/// Encode one event as a JSON line.
pub fn encode_event(e: &Event) -> Result<Vec<u8>, String> {
    let v = serde_json::to_vec(e).map_err(|e| e.to_string())?;
    if v.len() > MAX_FRAME {
        return Err("event exceeds frame limit".into());
    }
    Ok(v)
}

/// Decode one control frame (a JSON line without the newline).
#[allow(dead_code)]
pub fn decode_frame(line: &[u8]) -> Result<Event, String> {
    if line.is_empty() {
        return Err("empty frame".into());
    }
    if line.len() > MAX_FRAME {
        return Err("frame exceeds limit".into());
    }
    let req: serde_json::Value =
        serde_json::from_slice(line).map_err(|e| format!("bad frame: {e}"))?;
    // Requests from the app arrive as Request-shaped JSON; the engine reads
    // them via decode_request. This function decodes Event-shaped lines.
    let ev: Event = serde_json::from_value(req).map_err(|e| format!("bad frame: {e}"))?;
    if ev.kind.is_empty() {
        return Err("frame without type".into());
    }
    Ok(ev)
}

/// Decode a Request-shaped control frame.
pub fn decode_request(line: &[u8]) -> Result<Request, String> {
    if line.is_empty() {
        return Err("empty frame".into());
    }
    if line.len() > MAX_FRAME {
        return Err("frame exceeds limit".into());
    }
    let r: Request = serde_json::from_slice(line).map_err(|e| format!("bad frame: {e}"))?;
    if r.kind.is_empty() {
        return Err("frame without type".into());
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip() {
        let r = Request {
            kind: "select_interface".into(),
            if_index: 7,
            local_ip: "169.254.1.2".into(),
            ..Default::default()
        };
        let b = encode_request(&r).unwrap();
        let back = decode_request(&b).unwrap();
        assert_eq!(back.kind, "select_interface");
        assert_eq!(back.if_index, 7);
    }

    #[test]
    fn event_roundtrip() {
        let e = Event {
            kind: "hello_ack".into(),
            proto: Some(1),
            ok: Some(true),
            engine_version: Some("0.1.0".into()),
            ..Default::default()
        };
        let b = encode_event(&e).unwrap();
        let back = decode_frame(&b).unwrap();
        assert_eq!(back.kind, "hello_ack");
        assert_eq!(back.proto, Some(1));
    }

    #[test]
    fn rejects_bad_frames() {
        assert!(decode_request(b"").is_err());
        assert!(decode_request(b"not json").is_err());
        assert!(decode_request(b"{\"nonsense\":1}").is_err());
        let big = vec![b'a'; MAX_FRAME + 1];
        assert!(decode_request(&big).is_err());
    }
}
