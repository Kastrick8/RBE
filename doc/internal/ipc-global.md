# `ipc-global` — Zero-Plaintext Private Process-to-Process IPC

![Crate](https://img.shields.io/badge/Crate-ipc--global-7c3aed?style=flat-square) ![Cipher](https://img.shields.io/badge/Cipher-AES--256--GCM-brightgreen?style=flat-square) ![Location](https://img.shields.io/badge/Path-global%2Fipc-blue?style=flat-square)

Source: [`global/ipc/Cargo.toml`](../../global/ipc/Cargo.toml) · [`global/ipc/src/lib.rs`](../../global/ipc/src/lib.rs)

## Purpose & Boundary

`ipc-global` provides the shared encrypted framing, key derivation, and bounded I/O layer for all cross-process RBE links (`backend <=> service`, `service <=> service`, `backend <=> container` control link, `backend <=> vault`, and future `backend <=> engine-lib`).

- **`ipc-global` owns only the secure transport/envelope.** Domain payloads remain in `service-core`, `vault-client`, `container-ipc`, etc.
- **`container-ipc` (`container/ipc/`) stays internal to Container** for Container-specific worker/sandbox payloads.

## Wire Format (Zero Plaintext)

Every frame consists of two AES-256-GCM ciphertexts with **no magic bytes, no plaintext length, and no nonce on the wire**:

```text
[ 24 bytes ]  AES-256-GCM(k_hdr,  nonce = dir || (seq*2),   aad = context, pt = u32 payload_len | u16 pad_len | u16 kind)
[ N+16 B   ]  AES-256-GCM(k_body, nonce = dir || (seq*2+1), aad = hdr_pt,  pt = payload || random_pad)
```

- **Indistinguishable from random noise:** Passive sniffers see uniform ciphertext with no protocol markers or frame boundaries.
- **Bucket padding:** Payloads are padded with CSPRNG bytes up to power-of-two buckets (default minimum `256 B`) to obscure message-size fingerprints.
- **Optional chaff frames:** `send_chaff()` emits random-bucket decoy frames that receivers verify and silently discard.
- **Zero-oracle fail-closed:** Any bad authentication tag, wrong context, replay, or oversized frame returns `IpcError::AuthenticationFailed` / `FrameTooLarge`; callers close the stream silently with zero response bytes.

## Key Lifecycle

1. **Parent → Child:** Parent generates a 32-byte `SessionSeed::generate()` (`OsRng`) and passes it once over an inherited anonymous stdin/bootstrap pipe (never CLI args, env vars, or disk).
2. **Sibling ↔ Sibling (`service A <=> service B`):** Parent (`Service Mother` / `backend`) generates an ephemeral 32-byte pair seed and distributes it to both services over their already-encrypted parent channels.
3. **Directional subkeys & ratcheting:** `HKDF-SHA256` derives 4 distinct keys (`c2s/hdr`, `c2s/body`, `s2c/hdr`, `s2c/body`). Keys automatically ratchet forward via `HKDF-SHA256` every `rekey_interval` frames (default `16,384`) and immediately `zeroize` previous key material.
