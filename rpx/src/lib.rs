//! Standalone RPX CLI library (`/rpx/`, repo-split ready).
//!
//! Wires `package/core/{idtid,client,downloader}` together with `engine/crates/logger`
//! (`rbe-logger`), machine-wide `PATH` installation (`installer`), and RBE binary/source
//! acquisition (`bootstrap`).

#![forbid(unsafe_code)]

pub mod bootstrap;
pub mod installer;

pub use bootstrap::*;
pub use installer::*;
