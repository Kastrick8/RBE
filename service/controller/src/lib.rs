//! RBE Service Controller — owns Service Mother, worker process lifecycle,
//! restart directives, and authenticated controller IPC on top of `service-core`.

pub mod manager;
pub mod mother;

pub use manager::{
    ServiceCallError, ServiceExitReport, ServiceManager, ServiceRestartAuthority,
    ServiceRestartAuthorityFuture, ServiceRestartDirective, ServiceRuntimeState, ServiceSnapshot,
};
pub use mother::{
    new_service_mother_token, run_service_mother, ServiceMotherReady, ServiceMotherServer,
};
pub use service_core::*;
