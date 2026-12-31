//! Engine-to-engine wire protocol: versioned, length-prefixed framing over
//! mutually authenticated TLS 1.3 (see protocol/protocol.md).

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Wire protocol version negotiated in HELLO.
pub const WIRE_VERSION: u16 = 1;
/// Maximum frame payload (chunk data frames are capped separately).
pub const MAX_FRAME_PAYLOAD: usize = 64 << 20; // 64 MiB hard cap
/// Maximum control frame payload (JSON messages other than CHUNK_DATA).
pub const MAX_CONTROL_PAYLOAD: usize = 4 << 20;

#[derive(Debug, Error)]
pub enum FrameError {
    #[error("frame too large: {0}")]
    TooLarge(usize),
    #[error("unexpected end of stream")]
    Eof,
    #[error("invalid message type: {0}")]
    InvalidType(u16),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Message type codes (protocol/protocol.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u16)]
pub enum MsgType {
    Hello = 1,
    Challenge = 2,
    Auth = 3,
    PairConfirm = 4,
    SessionReady = 5,
    ManifestBegin = 6,
    ManifestEntry = 7,
    ManifestEnd = 8,
    TransferAccept = 9,
    FileBegin = 10,
    ChunkData = 11,
    ChunkAck = 12,
    FileCommit = 13,
    FileAbort = 14,
    TransferPause = 15,
    TransferResume = 16,
    TransferCancel = 17,
    Error = 18,
    Heartbeat = 19,
    Goodbye = 20,
}

impl MsgType {
    pub fn from_u16(v: u16) -> Option<Self> {
        match v {
            1 => Some(Self::Hello),
            2 => Some(Self::Challenge),
            3 => Some(Self::Auth),
            4 => Some(Self::PairConfirm),
            5 => Some(Self::SessionReady),
            6 => Some(Self::ManifestBegin),
            7 => Some(Self::ManifestEntry),
            8 => Some(Self::ManifestEnd),
            9 => Some(Self::TransferAccept),
            10 => Some(Self::FileBegin),
            11 => Some(Self::ChunkData),
            12 => Some(Self::ChunkAck),
            13 => Some(Self::FileCommit),
            14 => Some(Self::FileAbort),
            15 => Some(Self::TransferPause),
            16 => Some(Self::TransferResume),
            17 => Some(Self::TransferCancel),
            18 => Some(Self::Error),
            19 => Some(Self::Heartbeat),
            20 => Some(Self::Goodbye),
            _ => None,
        }
    }

    pub fn is_chunk_data(self) -> bool {
        matches!(self, Self::ChunkData)
    }
}

/// A received frame: type + payload. Chunk payloads stay raw; all other
/// payloads are bounded JSON.
pub struct Frame {
    pub kind: MsgType,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn json(kind: MsgType, value: &impl Serialize) -> Result<Self, FrameError> {
        let payload = serde_json::to_vec(value).map_err(|e| {
            FrameError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            ))
        })?;
        if payload.len() > MAX_CONTROL_PAYLOAD {
            return Err(FrameError::TooLarge(payload.len()));
        }
        Ok(Self { kind, payload })
    }

    pub fn json_as<T: for<'de> Deserialize<'de>>(&self) -> Result<T, FrameError> {
        serde_json::from_slice(&self.payload).map_err(|e| {
            FrameError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            ))
        })
    }
}

/// Wire format: [u32 LE total len][u16 LE type][payload]. Chunk frames
/// carry binary chunk payloads (see ChunkDataHeader); control frames JSON.
pub async fn read_frame<S>(stream: &mut S) -> Result<Frame, FrameError>
where
    S: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut hdr = [0u8; 6];
    read_exact_or_eof(stream, &mut hdr).await?;
    let total = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
    if !(2..=MAX_FRAME_PAYLOAD).contains(&total) {
        return Err(FrameError::TooLarge(total));
    }
    let kind = MsgType::from_u16(u16::from_le_bytes([hdr[4], hdr[5]])).ok_or(
        FrameError::InvalidType(u16::from_le_bytes([hdr[4], hdr[5]])),
    )?;
    let payload_len = total - 2;
    if !kind.is_chunk_data() && payload_len > MAX_CONTROL_PAYLOAD {
        return Err(FrameError::TooLarge(payload_len));
    }
    let mut payload = vec![0u8; payload_len];
    stream.read_exact(&mut payload).await?;
    Ok(Frame { kind, payload })
}

async fn read_exact_or_eof<S>(stream: &mut S, buf: &mut [u8]) -> Result<(), FrameError>
where
    S: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    match stream.read_exact(buf).await {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Err(FrameError::Eof),
        Err(e) => Err(e.into()),
    }
}

pub async fn write_frame<S>(stream: &mut S, frame: &Frame) -> Result<(), FrameError>
where
    S: tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::AsyncWriteExt;
    let total = 2 + frame.payload.len();
    if total > MAX_FRAME_PAYLOAD {
        return Err(FrameError::TooLarge(total));
    }
    let mut out = Vec::with_capacity(6 + frame.payload.len());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(frame.kind as u16).to_le_bytes());
    out.extend_from_slice(&frame.payload);
    stream.write_all(&out).await?;
    stream.flush().await?;
    Ok(())
}

/// Chunk frame payload layout (after MsgType::ChunkData):
/// [u64 file_id][u64 offset][u32 len][bytes len][blake3 32B digest].
pub const CHUNK_HEADER: usize = 8 + 8 + 4 + 32;

#[allow(dead_code)]
pub struct ChunkData<'a> {
    pub file_id: u64,
    pub offset: u64,
    pub data: &'a [u8],
}

pub fn encode_chunk(file_id: u64, offset: u64, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(CHUNK_HEADER - 32 + data.len() + 32);
    out.extend_from_slice(&file_id.to_le_bytes());
    out.extend_from_slice(&offset.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    let mut h = blake3::Hasher::new();
    h.update(&(file_id.to_le_bytes()));
    h.update(&(offset.to_le_bytes()));
    h.update(data);
    out.extend_from_slice(&h.finalize().as_bytes()[..]);
    out
}

pub struct DecodedChunk {
    pub file_id: u64,
    pub offset: u64,
    pub data: Vec<u8>,
}

pub fn decode_chunk(payload: &[u8]) -> Result<DecodedChunk, FrameError> {
    if payload.len() < CHUNK_HEADER {
        return Err(FrameError::TooLarge(payload.len()));
    }
    let file_id = u64::from_le_bytes(payload[0..8].try_into().unwrap());
    let offset = u64::from_le_bytes(payload[8..16].try_into().unwrap());
    let len = u32::from_le_bytes(payload[16..20].try_into().unwrap()) as usize;
    if payload.len() < CHUNK_HEADER - 32 + len + 32 {
        return Err(FrameError::TooLarge(payload.len()));
    }
    let data = payload[20..20 + len].to_vec();
    let digest = &payload[20 + len..20 + len + 32];
    let mut h = blake3::Hasher::new();
    h.update(&file_id.to_le_bytes());
    h.update(&offset.to_le_bytes());
    h.update(&data);
    if h.finalize().as_bytes()[..] != *digest {
        return Err(FrameError::InvalidType(0)); // digest mismatch reported via protocol error path
    }
    Ok(DecodedChunk {
        file_id,
        offset,
        data,
    })
}

/// HELLO payload (JSON): version + capabilities.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[allow(dead_code)]
pub struct Hello {
    pub wire_version: u16,
    pub engine_version: String,
    pub device_name: String,
    #[serde(default)]
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkAck {
    pub file_id: u64,
    pub offset: u64,
    pub ok: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frame_roundtrip() {
        let f = Frame::json(
            MsgType::Hello,
            &Hello {
                wire_version: WIRE_VERSION,
                engine_version: "t".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let (mut a, mut b) = tokio::io::duplex(4096);
        write_frame(&mut a, &f).await.unwrap();
        let got = read_frame(&mut b).await.unwrap();
        assert_eq!(got.kind, MsgType::Hello);
        let h: Hello = got.json_as().unwrap();
        assert_eq!(h.wire_version, 1);
    }

    #[test]
    fn chunk_roundtrip_and_tamper() {
        let data = vec![7u8; 1000];
        let enc = encode_chunk(42, 8192, &data);
        let dec = decode_chunk(&enc).unwrap();
        assert_eq!(dec.file_id, 42);
        assert_eq!(dec.offset, 8192);
        assert_eq!(dec.data, data);
        // Tamper with data: digest must reject.
        let mut enc2 = enc.clone();
        enc2[25] ^= 0xFF;
        assert!(decode_chunk(&enc2).is_err());
        // Truncated frame must fail bounds.
        assert!(decode_chunk(&enc[..CHUNK_HEADER - 1]).is_err());
    }

    #[tokio::test]
    async fn oversized_length_rejected() {
        // A header declaring a total length beyond the cap must be refused
        // before any payload allocation.
        let mut wire = Vec::new();
        wire.extend_from_slice(&(u32::MAX).to_le_bytes());
        wire.extend_from_slice(&(MsgType::Hello as u16).to_le_bytes());
        wire.extend_from_slice(&[0u8; 64]);
        let (mut a, mut b) = tokio::io::duplex(4096);
        use tokio::io::AsyncWriteExt;
        a.write_all(&wire).await.unwrap();
        a.shutdown().await.unwrap();
        match read_frame(&mut b).await {
            Err(FrameError::TooLarge(n)) => assert!(n > MAX_FRAME_PAYLOAD),
            other => panic!("expected TooLarge, got {:?}", other.map(|f| f.kind as u16)),
        }
    }

    #[test]
    fn control_frame_size_capped() {
        // Non-chunk control payloads above MAX_CONTROL_PAYLOAD are refused
        // at construction time, before any transport write can block.
        let big_json = vec![b'x'; MAX_CONTROL_PAYLOAD + 1];
        let f = Frame::json(MsgType::ManifestEntry, &big_json);
        assert!(matches!(f, Err(FrameError::TooLarge(_))));
        // A normal control payload still constructs.
        assert!(Frame::json(MsgType::ManifestEntry, &serde_json::json!({"ok": true})).is_ok());
    }
}
