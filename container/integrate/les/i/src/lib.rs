//! Container ↔ LES integration (`container/integrate/les/i`).
//!
//! Connects RBE's Language Executor System (`les-core` + `les-scripter`) into
//! `container` with:
//! - [`config`]: `settings.json` `les` group schema, `nodejs:24.x.x^^` generation-rolling
//!   version parser, and `.module` / `.service` auto-detection for clean relaunch.
//! - [`builtins`]: Unified `builtins::script` dispatch for BOTH `.module` and `.service`.
//! - [`lc`]: Language Cache (`rbe.sys.les.lc.<lang>`) planner for Node.js (`package.json`
//!   → `node_modules` + `NODE_PATH` + `NODE_COMPILE_CACHE`) and Python (`PYTHONPATH` +
//!   `PYTHONPYCACHEPREFIX`).

#![forbid(unsafe_code)]

pub mod builtins;
pub mod config;
pub mod lc;

pub use builtins::*;
pub use config::*;
pub use lc::*;
