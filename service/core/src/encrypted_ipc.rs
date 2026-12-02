//! Encrypted `ipc-global` transport bridge for `backend <=> service` and
//! `service <=> service` `ServiceRequest` / `ServiceResponse` frames.
//!
//! Uses AES-256-GCM zero-plaintext framing from [`ipc_global`] so local
//! loopback traffic between services or between `backend` and `service`
//! exposes no plaintext JSON, headers, or lengths on the wire.

use ipc_global::{ChannelConfig, EncryptedChannel, EndpointRole, FrameKind, IpcError, SessionSeed};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::{ServiceRequest, ServiceResponse};

/// Domain context label bound into HKDF and AEAD AAD for service IPC links.
pub const SERVICE_IPC_CONTEXT: &[u8] = b"rbe-service-ipc/v1";

/// Typed encrypted channel carrying [`ServiceRequest`] and [`ServiceResponse`]
/// frames over any Tokio `AsyncRead + AsyncWrite` stream via `ipc-global`.
pub struct EncryptedServiceChannel<S> {
    inner: EncryptedChannel<S>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> EncryptedServiceChannel<S> {
    /// Wrap an established stream using `seed` and `role` (`Client` or `Server`).
    pub fn new(stream: S, seed: &SessionSeed, role: EndpointRole) -> Self {
        Self {
            inner: EncryptedChannel::new(
                stream,
                seed,
                role,
                SERVICE_IPC_CONTEXT,
                ChannelConfig::default(),
            ),
        }
    }

    /// Encrypt and send a [`ServiceRequest`] frame.
    pub async fn send_request(&mut self, req: &ServiceRequest) -> Result<(), IpcError> {
        let bytes = serde_json::to_vec(req).map_err(|_| IpcError::AuthenticationFailed)?;
        self.inner.send(FrameKind::Request, &bytes).await
    }

    /// Receive, authenticate, and decode a [`ServiceRequest`] frame.
    pub async fn recv_request(&mut self) -> Result<ServiceRequest, IpcError> {
        let frame = self.inner.recv().await?;
        serde_json::from_slice(&frame.payload).map_err(|_| IpcError::AuthenticationFailed)
    }

    /// Encrypt and send a [`ServiceResponse`] frame.
    pub async fn send_response(&mut self, resp: &ServiceResponse) -> Result<(), IpcError> {
        let bytes = serde_json::to_vec(resp).map_err(|_| IpcError::AuthenticationFailed)?;
        self.inner.send(FrameKind::Response, &bytes).await
    }

    /// Receive, authenticate, and decode a [`ServiceResponse`] frame.
    pub async fn recv_response(&mut self) -> Result<ServiceResponse, IpcError> {
        let frame = self.inner.recv().await?;
        serde_json::from_slice(&frame.payload).map_err(|_| IpcError::AuthenticationFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::{TcpListener, TcpStream};

    #[tokio::test]
    async fn encrypted_service_channel_roundtrip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seed = SessionSeed::generate();

        let srv_seed = seed.clone();
        let server = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut ch = EncryptedServiceChannel::new(sock, &srv_seed, EndpointRole::Server);
            let req = ch.recv_request().await.unwrap();
            assert!(matches!(req, ServiceRequest::Health { ref token } if token == "tok"));
            ch.send_response(&ServiceResponse::Ok {
                value: serde_json::json!({"ok": true}),
            })
            .await
            .unwrap();
        });

        let sock = TcpStream::connect(addr).await.unwrap();
        let mut ch = EncryptedServiceChannel::new(sock, &seed, EndpointRole::Client);
        ch.send_request(&ServiceRequest::Health {
            token: "tok".into(),
        })
        .await
        .unwrap();
        let resp = ch.recv_response().await.unwrap();
        assert!(matches!(resp, ServiceResponse::Ok { .. }));
        server.await.unwrap();
    }
}
