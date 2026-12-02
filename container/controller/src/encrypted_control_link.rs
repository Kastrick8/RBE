//! Encrypted `backend <=> container` control-link wrapper built on [`ipc_global`].
//!
//! Container's internal worker/sandbox wire payloads remain owned by
//! `container-ipc` (`container/ipc/`); this module wraps the external
//! `backend <=> container` control stream in `ipc-global`'s zero-plaintext
//! AES-256-GCM framing.

use ipc_global::{ChannelConfig, EncryptedChannel, EndpointRole, FrameKind, IpcError, SessionSeed};
use tokio::io::{AsyncRead, AsyncWrite};

/// Domain context label bound into HKDF and AEAD AAD for Container control links.
pub const CONTAINER_CONTROL_IPC_CONTEXT: &[u8] = b"rbe-container-control-ipc/v1";

/// Encrypted control-plane channel for `backend <=> container` links.
pub struct EncryptedControlLink<S> {
    inner: EncryptedChannel<S>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> EncryptedControlLink<S> {
    /// Wrap an established control-plane stream with AES-256-GCM zero-plaintext framing.
    pub fn new(stream: S, seed: &SessionSeed, role: EndpointRole) -> Self {
        Self {
            inner: EncryptedChannel::new(
                stream,
                seed,
                role,
                CONTAINER_CONTROL_IPC_CONTEXT,
                ChannelConfig::default(),
            ),
        }
    }

    /// Encrypt and transmit a serialized control-plane frame.
    pub async fn send_bytes(&mut self, kind: FrameKind, payload: &[u8]) -> Result<(), IpcError> {
        self.inner.send(kind, payload).await
    }

    /// Authenticate and decrypt the next control-plane frame.
    pub async fn recv_bytes(&mut self) -> Result<(FrameKind, Vec<u8>), IpcError> {
        let frame = self.inner.recv().await?;
        Ok((frame.kind, frame.payload))
    }
}
