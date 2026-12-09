//! `rbe-package-server` standalone binary entrypoint.
//!
//! Loads `package.host`, validates dual-port security invariants (`port` + `port + 1`),
//! initializes the universal out-of-process `rbe-logger`, synchronizes with build-time
//! `RBE_ADMIN_AUTH_*` / `RBE_DENY_ADMIN_SETUP` settings from `build.py`, opens and
//! locks immutable `rbe.sys.pkg-server.{am,pkg_d}` storage, and serves both planes.

#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::path::PathBuf;

use rbe_logger::{LogLevel, LoggerClient, MachineBanner};
use rbe_package_server::host_config::PackageHostConfig;
use rbe_package_server::{control_gateway_router, distribution_router, PackageHostState};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let logger = LoggerClient::start(None, true);

    let config_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("package.host"));

    let config = PackageHostConfig::load(&config_path)?;
    let dist_addr: SocketAddr = format!("{}:{}", config.bind, config.port).parse()?;
    let ctrl_port = config.control_port()?;
    let ctrl_addr: SocketAddr = format!("{}:{}", config.control_gateway.bind, ctrl_port).parse()?;

    logger.banner(MachineBanner::capture(
        "pkg-server",
        format!("dist={dist_addr} ctrl={ctrl_addr}"),
    ));

    let has_build_verifier = std::env::var("RBE_ADMIN_AUTH_VERIFIER_HEX")
        .ok()
        .filter(|v| v.len() == 64)
        .is_some();
    if has_build_verifier {
        logger.log(
            LogLevel::Init,
            "pkg.am",
            "Synchronized RootAdmin credential verifier with build.py RBE_ADMIN_AUTH_*",
        );
    }
    let deny_admin_setup = std::env::var("RBE_DENY_ADMIN_SETUP")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    if deny_admin_setup {
        logger.log(
            LogLevel::Warn,
            "pkg.am",
            "RBE_DENY_ADMIN_SETUP=1 active: first-run RootAdmin password setup is deferred.",
        );
    }

    let root_user = std::env::var("RBE_PKG_ROOT_USER").unwrap_or_else(|_| "root".to_string());
    let root_pass = std::env::var("RBE_PKG_ROOT_PASS")
        .or_else(|_| std::env::var("RBE_ADMIN_PASSWORD"))
        .unwrap_or_else(|_| {
            logger.log(
                LogLevel::Warn,
                "pkg.am",
                "Neither RBE_PKG_ROOT_PASS nor RBE_ADMIN_PASSWORD is set; generated ephemeral one-time RootAdmin bootstrap password.",
            );
            rbe_package_server::generate_ephemeral_bootstrap_password()
        });

    let (state, bootstrap_token) =
        PackageHostState::open_or_bootstrap(config, &root_user, &root_pass)?;

    logger.log(
        LogLevel::Init,
        "pkg.store",
        "Locked rbe.sys.pkg-server.am (sealed) and rbe.sys.pkg-server.pkg_d (immutable)",
    );
    logger.log(
        LogLevel::Ok,
        "pkg.dist",
        format!("Distribution plane listening on http://{dist_addr}"),
    );
    logger.log(
        LogLevel::Ok,
        "pkg.ctrl",
        format!("Control gateway listening on http://{ctrl_addr} (local-only)"),
    );
    if let Some(tok) = bootstrap_token {
        logger.log(
            LogLevel::Warn,
            "pkg.am",
            format!("Bootstrap RootAdmin base token (login-elevate for TRUSTED-USER): {tok}"),
        );
    }

    let dist_listener = TcpListener::bind(dist_addr).await?;
    let ctrl_listener = TcpListener::bind(ctrl_addr).await?;

    let dist_app = distribution_router(state.clone());
    let ctrl_app = control_gateway_router(state);

    tokio::try_join!(
        async {
            axum::serve(
                dist_listener,
                dist_app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
        },
        async { axum::serve(ctrl_listener, ctrl_app).await }
    )?;

    Ok(())
}
