//! # `ipc-global` — Zero-Plaintext Encrypted Process-to-Process IPC
//!
//! Shared security-first IPC framing and transport layer for RBE processes
//! (`backend <=> service`, `service <=> service`, `backend <=> container`,
//! `backend <=> vault`, and future `backend <=> engine-lib`).
//!
//! ## Wire security properties
//!
//! Every frame placed on the wire is **indistinguishable from uniform random
//! noise** to passive or active local observers:
//!
//! 1. **Zero plaintext headers, lengths, or nonces:**
//!    - First 24 bytes: `AES-256-GCM(k_hdr, nonce = seq*2, aad = conn_id, pt = [payload_len: u32 | pad_len: u16 | kind: u16])`
//!    - Next `payload_len + pad_len + 16` bytes: `AES-256-GCM(k_body, nonce = seq*2+1, aad = hdr_pt, pt = [payload || random_pad])`
//! 2. **Implicit monotonic nonces:** Nonces are derived locally from the per-direction
//!    `u64` frame counter (`seq`). No nonce bytes cross the wire; replay, reordering,
//!    or truncation breaks authentication immediately.
//! 3. **Power-of-two bucket padding:** Payloads are padded with CSPRNG bytes up to
//!    fixed size buckets so traffic-length analysis cannot fingerprint message types.
//! 4. **Zero-oracle fail-closed behavior:** Any bad AEAD tag or oversized length
//!    returns `IpcError::AuthenticationFailed` so callers drop the socket silently
//!    without emitting any error bytes back to a probing peer.
//! 5. **HKDF-SHA256 directional subkeys + automatic key ratcheting:** Client and
//!    server never share a keystream, and keys automatically ratchet forward and
//!    zeroize old key material every `rekey_interval` frames.

#![forbid(unsafe_code)]

use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use hkdf::Hkdf;
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::Sha256;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Encrypted header size on the wire: 8-byte plaintext header + 16-byte GCM tag.
pub const ENCRYPTED_HEADER_BYTES: usize = 8 + 16;

/// AES-256-GCM authentication tag size in bytes.
pub const GCM_TAG_BYTES: usize = 16;

/// Default hard upper bound for a single decrypted frame payload + padding (4 MiB).
pub const DEFAULT_MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// Default per-frame read/write timeout.
pub const DEFAULT_IO_TIMEOUT: Duration = Duration::from_secs(5);

/// Default number of frames before directional keys automatically ratchet forward.
pub const DEFAULT_REKEY_INTERVAL: u64 = 16_384;

/// Default minimum bucket size for random traffic padding (256 bytes).
pub const DEFAULT_PADDING_BUCKET_BYTES: usize = 256;

/// Message kind carried inside the encrypted 8-byte header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum FrameKind {
    /// Application request frame.
    Request = 1,
    /// Application response frame.
    Response = 2,
    /// Unsolicited asynchronous event frame.
    Event = 3,
    /// Decoy / chaff frame silently discarded by the receiver to obscure timing.
    Chaff = 4,
}

impl FrameKind {
    fn from_u16(raw: u16) -> Option<Self> {
        match raw {
            1 => Some(Self::Request),
            2 => Some(Self::Response),
            3 => Some(Self::Event),
            4 => Some(Self::Chaff),
            _ => None,
        }
    }
}

/// Endpoint role determining which HKDF directional subkey pair is used for send vs receive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointRole {
    /// Initiating side (e.g., `backend` connecting to a child or peer).
    Client,
    /// Listening side (e.g., `service`, `container`, or `vault` daemon).
    Server,
}

/// Errors produced by `ipc-global`.
///
/// Security contract: callers MUST NOT send error details back over the wire when
/// `AuthenticationFailed` or `FrameTooLarge` occurs — close the transport silently.
#[derive(Debug, Error)]
pub enum IpcError {
    /// AEAD verification failed, header was malformed, or key material did not match.
    #[error("ipc authentication failed")]
    AuthenticationFailed,
    /// Peer declared a frame larger than the configured `max_frame_bytes` budget.
    #[error("ipc frame exceeded maximum size ({size} > {max})")]
    FrameTooLarge { size: usize, max: usize },
    /// Sequence counter exhausted (requires re-establishing session).
    #[error("ipc sequence counter exhausted")]
    SequenceExhausted,
    /// Underlying I/O operation timed out.
    #[error("ipc io timed out")]
    Timeout,
    /// Underlying stream I/O error.
    #[error("ipc io error: {0}")]
    Io(#[from] std::io::Error),
}

/// 32-byte secret session seed shared once out-of-band (e.g., inherited stdin pipe).
/// Automatically zeroized on drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SessionSeed([u8; 32]);

impl SessionSeed {
    /// Generate a fresh cryptographically secure 256-bit session seed from the OS CSPRNG.
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        Self(bytes)
    }

    /// Construct a seed from raw 32-byte material (e.g., read from an inherited bootstrap pipe).
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Borrow the raw 32-byte seed material (for one-time pipe transfer only).
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Tunable bounds and padding configuration for an encrypted IPC channel.
#[derive(Debug, Clone, Copy)]
pub struct ChannelConfig {
    /// Hard cap on `payload_len + pad_len` accepted per frame.
    pub max_frame_bytes: usize,
    /// Per-operation read/write deadline.
    pub io_timeout: Duration,
    /// Minimum bucket size for power-of-two random padding (`0` disables padding).
    pub padding_bucket_bytes: usize,
    /// Number of frames sent/received before ratcheting directional keys via HKDF.
    pub rekey_interval: u64,
}

impl Default for ChannelConfig {
    fn default() -> Self {
        Self {
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            io_timeout: DEFAULT_IO_TIMEOUT,
            padding_bucket_bytes: DEFAULT_PADDING_BUCKET_BYTES,
            rekey_interval: DEFAULT_REKEY_INTERVAL,
        }
    }
}

/// Decrypted application frame returned by [`EncryptedChannel::recv`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpcFrame {
    pub kind: FrameKind,
    pub payload: Vec<u8>,
}

/// Directional key state (separate header & body keys + monotonic frame counter).
#[derive(Zeroize, ZeroizeOnDrop)]
struct DirectionalKeys {
    hdr_key: [u8; 32],
    body_key: [u8; 32],
    seq: u64,
    direction_tag: u8,
}

impl DirectionalKeys {
    /// Derive a 96-bit AES-GCM nonce from the direction tag and monotonic counter.
    /// Header uses `seq * 2`; body uses `seq * 2 + 1`, guaranteeing strict uniqueness.
    fn nonce(&self, is_body: bool) -> Result<[u8; 12], IpcError> {
        let half = self.seq.checked_mul(2).ok_or(IpcError::SequenceExhausted)?;
        let counter = if is_body {
            half.checked_add(1).ok_or(IpcError::SequenceExhausted)?
        } else {
            half
        };
        let mut out = [0u8; 12];
        out[0] = self.direction_tag;
        out[4..12].copy_from_slice(&counter.to_le_bytes());
        Ok(out)
    }

    /// One-way HKDF-SHA256 ratchet: replaces both keys in place and zeroes the old ones.
    fn ratchet(&mut self, domain_label: &[u8]) {
        let mut ikm = [0u8; 64];
        ikm[..32].copy_from_slice(&self.hdr_key);
        ikm[32..].copy_from_slice(&self.body_key);
        let hk = Hkdf::<Sha256>::new(Some(domain_label), &ikm);
        let mut next_hdr = [0u8; 32];
        let mut next_body = [0u8; 32];
        hk.expand(b"rbe-ipc-v1/rekey/hdr", &mut next_hdr)
            .expect("32-byte HKDF output is always valid");
        hk.expand(b"rbe-ipc-v1/rekey/body", &mut next_body)
            .expect("32-byte HKDF output is always valid");
        self.hdr_key.zeroize();
        self.body_key.zeroize();
        ikm.zeroize();
        self.hdr_key = next_hdr;
        self.body_key = next_body;
    }
}

/// Stateful AES-256-GCM framing codec usable independently or via [`EncryptedChannel`].
pub struct CipherState {
    send: DirectionalKeys,
    recv: DirectionalKeys,
    context_aad: Vec<u8>,
    config: ChannelConfig,
}

impl CipherState {
    /// Derive directional send/receive subkeys from `seed`, `role`, and `context`
    /// (e.g., `"backend->service:auth"`). Both sides MUST pass the exact same `seed`
    /// and `context`, with opposite `EndpointRole` values.
    pub fn new(
        seed: &SessionSeed,
        role: EndpointRole,
        context: impl AsRef<[u8]>,
        config: ChannelConfig,
    ) -> Self {
        let ctx = context.as_ref();
        let hk = Hkdf::<Sha256>::new(Some(ctx), seed.as_bytes());

        let mut c2s_hdr = [0u8; 32];
        let mut c2s_body = [0u8; 32];
        let mut s2c_hdr = [0u8; 32];
        let mut s2c_body = [0u8; 32];

        hk.expand(b"rbe-ipc-v1/c2s/hdr", &mut c2s_hdr)
            .expect("32-byte HKDF output is always valid");
        hk.expand(b"rbe-ipc-v1/c2s/body", &mut c2s_body)
            .expect("32-byte HKDF output is always valid");
        hk.expand(b"rbe-ipc-v1/s2c/hdr", &mut s2c_hdr)
            .expect("32-byte HKDF output is always valid");
        hk.expand(b"rbe-ipc-v1/s2c/body", &mut s2c_body)
            .expect("32-byte HKDF output is always valid");

        let c2s = DirectionalKeys {
            hdr_key: c2s_hdr,
            body_key: c2s_body,
            seq: 0,
            direction_tag: 0x01,
        };
        let s2c = DirectionalKeys {
            hdr_key: s2c_hdr,
            body_key: s2c_body,
            seq: 0,
            direction_tag: 0x02,
        };

        let (send, recv) = match role {
            EndpointRole::Client => (c2s, s2c),
            EndpointRole::Server => (s2c, c2s),
        };

        Self {
            send,
            recv,
            context_aad: ctx.to_vec(),
            config,
        }
    }

    /// Compute random bucket padding length so the encrypted body lands on a
    /// power-of-two bucket >= `padding_bucket_bytes`, capped to `u16::MAX` and `max_frame_bytes`.
    fn compute_pad_len(&self, payload_len: usize) -> usize {
        let min_bucket = self.config.padding_bucket_bytes;
        if min_bucket == 0 {
            return 0;
        }
        let target = payload_len.max(min_bucket).next_power_of_two();
        let capped = target.min(self.config.max_frame_bytes);
        let raw_pad = capped.saturating_sub(payload_len);
        raw_pad.min(u16::MAX as usize)
    }

    /// Encrypt one frame into wire bytes containing zero plaintext metadata.
    pub fn seal(&mut self, kind: FrameKind, payload: &[u8]) -> Result<Vec<u8>, IpcError> {
        if payload.len() > self.config.max_frame_bytes {
            return Err(IpcError::FrameTooLarge {
                size: payload.len(),
                max: self.config.max_frame_bytes,
            });
        }

        let pad_len = self.compute_pad_len(payload.len());
        let total_plain = payload.len() + pad_len;
        if total_plain > self.config.max_frame_bytes {
            return Err(IpcError::FrameTooLarge {
                size: total_plain,
                max: self.config.max_frame_bytes,
            });
        }

        // Build 8-byte header plaintext: [payload_len: u32 LE | pad_len: u16 LE | kind: u16 LE]
        let mut hdr_pt = [0u8; 8];
        hdr_pt[0..4].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        hdr_pt[4..6].copy_from_slice(&(pad_len as u16).to_le_bytes());
        hdr_pt[6..8].copy_from_slice(&(kind as u16).to_le_bytes());

        let hdr_nonce = self.send.nonce(false)?;
        let body_nonce = self.send.nonce(true)?;

        let hdr_cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.send.hdr_key));
        let body_cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.send.body_key));

        let enc_hdr = hdr_cipher
            .encrypt(
                Nonce::from_slice(&hdr_nonce),
                Payload {
                    msg: &hdr_pt,
                    aad: &self.context_aad,
                },
            )
            .map_err(|_| IpcError::AuthenticationFailed)?;

        // Assemble [payload || CSPRNG pad] and bind hdr_pt as AAD so header/body cannot be mixed
        let mut body_pt = Vec::with_capacity(total_plain);
        body_pt.extend_from_slice(payload);
        if pad_len > 0 {
            let start = body_pt.len();
            body_pt.resize(total_plain, 0);
            OsRng.fill_bytes(&mut body_pt[start..]);
        }

        let enc_body = body_cipher
            .encrypt(
                Nonce::from_slice(&body_nonce),
                Payload {
                    msg: &body_pt,
                    aad: &hdr_pt,
                },
            )
            .map_err(|_| IpcError::AuthenticationFailed)?;

        body_pt.zeroize();

        // Advance monotonic counter and ratchet keys when reaching rekey_interval
        self.send.seq = self
            .send
            .seq
            .checked_add(1)
            .ok_or(IpcError::SequenceExhausted)?;
        if self.config.rekey_interval > 0
            && self.send.seq.is_multiple_of(self.config.rekey_interval)
        {
            self.send.ratchet(&self.context_aad);
        }

        let mut wire = Vec::with_capacity(enc_hdr.len() + enc_body.len());
        wire.extend_from_slice(&enc_hdr);
        wire.extend_from_slice(&enc_body);
        Ok(wire)
    }

    /// Decrypt and validate the 24-byte encrypted header, returning
    /// `(payload_len, pad_len, kind, raw_hdr_pt_for_aad)`.
    pub fn open_header(
        &self,
        enc_hdr: &[u8; ENCRYPTED_HEADER_BYTES],
    ) -> Result<(usize, usize, FrameKind, [u8; 8]), IpcError> {
        let hdr_nonce = self.recv.nonce(false)?;
        let hdr_cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.recv.hdr_key));
        let pt = hdr_cipher
            .decrypt(
                Nonce::from_slice(&hdr_nonce),
                Payload {
                    msg: enc_hdr,
                    aad: &self.context_aad,
                },
            )
            .map_err(|_| IpcError::AuthenticationFailed)?;

        if pt.len() != 8 {
            return Err(IpcError::AuthenticationFailed);
        }
        let mut hdr_pt = [0u8; 8];
        hdr_pt.copy_from_slice(&pt);

        let payload_len = u32::from_le_bytes([hdr_pt[0], hdr_pt[1], hdr_pt[2], hdr_pt[3]]) as usize;
        let pad_len = u16::from_le_bytes([hdr_pt[4], hdr_pt[5]]) as usize;
        let kind_raw = u16::from_le_bytes([hdr_pt[6], hdr_pt[7]]);
        let kind = FrameKind::from_u16(kind_raw).ok_or(IpcError::AuthenticationFailed)?;

        let total = payload_len
            .checked_add(pad_len)
            .ok_or(IpcError::AuthenticationFailed)?;
        if total > self.config.max_frame_bytes {
            return Err(IpcError::FrameTooLarge {
                size: total,
                max: self.config.max_frame_bytes,
            });
        }

        Ok((payload_len, pad_len, kind, hdr_pt))
    }

    /// Decrypt the encrypted body using the authenticated header bytes as AAD,
    /// strip random bucket padding, and advance the receive counter/ratchet.
    pub fn open_body(
        &mut self,
        enc_body: &[u8],
        payload_len: usize,
        kind: FrameKind,
        hdr_pt: &[u8; 8],
    ) -> Result<IpcFrame, IpcError> {
        let body_nonce = self.recv.nonce(true)?;
        let body_cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.recv.body_key));
        let mut pt = body_cipher
            .decrypt(
                Nonce::from_slice(&body_nonce),
                Payload {
                    msg: enc_body,
                    aad: hdr_pt,
                },
            )
            .map_err(|_| IpcError::AuthenticationFailed)?;

        if pt.len() < payload_len {
            return Err(IpcError::AuthenticationFailed);
        }
        pt.truncate(payload_len);

        self.recv.seq = self
            .recv
            .seq
            .checked_add(1)
            .ok_or(IpcError::SequenceExhausted)?;
        if self.config.rekey_interval > 0
            && self.recv.seq.is_multiple_of(self.config.rekey_interval)
        {
            self.recv.ratchet(&self.context_aad);
        }

        Ok(IpcFrame { kind, payload: pt })
    }
}

/// Async encrypted IPC channel wrapping any Tokio `AsyncRead + AsyncWrite` transport
/// (loopback TCP, Unix domain socket, Windows named pipe, or stdio pipe).
pub struct EncryptedChannel<S> {
    stream: S,
    cipher: CipherState,
}

impl<S: AsyncRead + AsyncWrite + Unpin> EncryptedChannel<S> {
    /// Wrap an established byte stream with AES-256-GCM zero-plaintext framing.
    pub fn new(
        stream: S,
        seed: &SessionSeed,
        role: EndpointRole,
        context: impl AsRef<[u8]>,
        config: ChannelConfig,
    ) -> Self {
        Self {
            stream,
            cipher: CipherState::new(seed, role, context, config),
        }
    }

    /// Encrypt and transmit a single frame within `io_timeout`.
    pub async fn send(&mut self, kind: FrameKind, payload: &[u8]) -> Result<(), IpcError> {
        let wire = self.cipher.seal(kind, payload)?;
        let timeout = self.cipher.config.io_timeout;
        tokio::time::timeout(timeout, async {
            self.stream.write_all(&wire).await?;
            self.stream.flush().await
        })
        .await
        .map_err(|_| IpcError::Timeout)??;
        Ok(())
    }

    /// Emit a decoy chaff frame of random payload length to obscure idle timing.
    pub async fn send_chaff(&mut self) -> Result<(), IpcError> {
        let mut noise = [0u8; 32];
        OsRng.fill_bytes(&mut noise);
        self.send(FrameKind::Chaff, &noise).await
    }

    /// Read, authenticate, and decrypt the next non-chaff application frame.
    ///
    /// Chaff frames are silently verified and discarded. Any authentication failure
    /// returns `IpcError::AuthenticationFailed` immediately without writing anything
    /// back to the peer (zero-oracle).
    pub async fn recv(&mut self) -> Result<IpcFrame, IpcError> {
        let timeout = self.cipher.config.io_timeout;
        loop {
            let mut enc_hdr = [0u8; ENCRYPTED_HEADER_BYTES];
            tokio::time::timeout(timeout, self.stream.read_exact(&mut enc_hdr))
                .await
                .map_err(|_| IpcError::Timeout)??;

            let (payload_len, pad_len, kind, hdr_pt) = self.cipher.open_header(&enc_hdr)?;
            let body_wire_len = payload_len + pad_len + GCM_TAG_BYTES;
            let mut enc_body = vec![0u8; body_wire_len];
            tokio::time::timeout(timeout, self.stream.read_exact(&mut enc_body))
                .await
                .map_err(|_| IpcError::Timeout)??;

            let frame = self
                .cipher
                .open_body(&enc_body, payload_len, kind, &hdr_pt)?;
            if frame.kind == FrameKind::Chaff {
                continue;
            }
            return Ok(frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::{TcpListener, TcpStream};

    #[test]
    fn wire_bytes_contain_zero_plaintext_and_pad_to_buckets() {
        let seed = SessionSeed::generate();
        let mut client = CipherState::new(
            &seed,
            EndpointRole::Client,
            "backend->service",
            ChannelConfig::default(),
        );
        let mut server = CipherState::new(
            &seed,
            EndpointRole::Server,
            "backend->service",
            ChannelConfig::default(),
        );

        let secret = b"TOP_SECRET_RBE_PAYLOAD_12345";
        let wire = client.seal(FrameKind::Request, secret).unwrap();

        // Wire length must be 24 (enc hdr) + 256 (bucket) + 16 (body tag) = 296 bytes
        assert_eq!(wire.len(), ENCRYPTED_HEADER_BYTES + 256 + GCM_TAG_BYTES);
        // Plaintext must never appear anywhere on the wire
        assert!(!wire.windows(secret.len()).any(|w| w == secret));

        let enc_hdr: [u8; ENCRYPTED_HEADER_BYTES] =
            wire[..ENCRYPTED_HEADER_BYTES].try_into().unwrap();
        let (plen, _pad, kind, hdr_pt) = server.open_header(&enc_hdr).unwrap();
        let frame = server
            .open_body(&wire[ENCRYPTED_HEADER_BYTES..], plen, kind, &hdr_pt)
            .unwrap();
        assert_eq!(frame.kind, FrameKind::Request);
        assert_eq!(frame.payload, secret);
    }

    #[test]
    fn tamper_replay_and_wrong_context_fail_closed() {
        let seed = SessionSeed::generate();
        let mut client = CipherState::new(
            &seed,
            EndpointRole::Client,
            "svcA->svcB",
            ChannelConfig::default(),
        );
        let mut server = CipherState::new(
            &seed,
            EndpointRole::Server,
            "svcA->svcB",
            ChannelConfig::default(),
        );
        let wrong_ctx = CipherState::new(
            &seed,
            EndpointRole::Server,
            "svcA->svcC",
            ChannelConfig::default(),
        );

        let wire = client.seal(FrameKind::Request, b"hello").unwrap();
        let enc_hdr: [u8; ENCRYPTED_HEADER_BYTES] =
            wire[..ENCRYPTED_HEADER_BYTES].try_into().unwrap();

        // Wrong domain context fails header authentication immediately
        assert!(matches!(
            wrong_ctx.open_header(&enc_hdr),
            Err(IpcError::AuthenticationFailed)
        ));

        // Single flipped bit in header fails authentication
        let mut bad_hdr = enc_hdr;
        bad_hdr[3] ^= 0x01;
        assert!(matches!(
            server.open_header(&bad_hdr),
            Err(IpcError::AuthenticationFailed)
        ));

        // Valid decrypt succeeds once...
        let (plen, _, kind, hdr_pt) = server.open_header(&enc_hdr).unwrap();
        server
            .open_body(&wire[ENCRYPTED_HEADER_BYTES..], plen, kind, &hdr_pt)
            .unwrap();

        // ...replaying the exact same wire frame fails immediately because seq advanced!
        assert!(matches!(
            server.open_header(&enc_hdr),
            Err(IpcError::AuthenticationFailed)
        ));
    }

    #[test]
    fn automatic_key_ratcheting_stays_in_sync() {
        let seed = SessionSeed::generate();
        let cfg = ChannelConfig {
            rekey_interval: 3,
            ..ChannelConfig::default()
        };
        let mut client = CipherState::new(&seed, EndpointRole::Client, "ratchet-test", cfg);
        let mut server = CipherState::new(&seed, EndpointRole::Server, "ratchet-test", cfg);

        for i in 0..10u32 {
            let msg = format!("msg-{i}");
            let wire = client.seal(FrameKind::Event, msg.as_bytes()).unwrap();
            let enc_hdr: [u8; ENCRYPTED_HEADER_BYTES] =
                wire[..ENCRYPTED_HEADER_BYTES].try_into().unwrap();
            let (plen, _, kind, hdr_pt) = server.open_header(&enc_hdr).unwrap();
            let frame = server
                .open_body(&wire[ENCRYPTED_HEADER_BYTES..], plen, kind, &hdr_pt)
                .unwrap();
            assert_eq!(frame.payload, msg.as_bytes());
        }
    }

    #[tokio::test]
    async fn encrypted_channel_roundtrip_and_chaff_skip_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seed = SessionSeed::generate();

        let server_seed = seed.clone();
        let server_task = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut ch = EncryptedChannel::new(
                sock,
                &server_seed,
                EndpointRole::Server,
                "tcp-link",
                ChannelConfig::default(),
            );
            let req = ch.recv().await.unwrap();
            assert_eq!(req.kind, FrameKind::Request);
            assert_eq!(req.payload, b"ping");
            ch.send_chaff().await.unwrap();
            ch.send(FrameKind::Response, b"pong").await.unwrap();
        });

        let sock = TcpStream::connect(addr).await.unwrap();
        let mut ch = EncryptedChannel::new(
            sock,
            &seed,
            EndpointRole::Client,
            "tcp-link",
            ChannelConfig::default(),
        );
        ch.send_chaff().await.unwrap();
        ch.send(FrameKind::Request, b"ping").await.unwrap();
        let resp = ch.recv().await.unwrap();
        assert_eq!(resp.kind, FrameKind::Response);
        assert_eq!(resp.payload, b"pong");

        server_task.await.unwrap();
    }
}
