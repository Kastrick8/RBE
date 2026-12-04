//! Local internal RBE library helper (`dep/lib.exe`, NEVER placed on `PATH`).
//!
//! Operated strictly internally by `backend.exe`, `container.exe`, `service.exe`,
//! and `rpx.exe` to run embedded package-server hosting and internal RBE operations.

#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::path::PathBuf;

use engine_global_idtid::{MachineTelemetry, SealedMachineIdentity};
use rbe_logger::{LogLevel, LoggerClient, MachineBanner};
use rbe_package_server::host_config::PackageHostConfig;
use rbe_package_server::{control_gateway_router, distribution_router, PackageHostState};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = resolve_mode(&args);

    match mode {
        "--pkg-server" => {
            let logger = LoggerClient::start(None, true);
            let config_path = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("package.host"));
            let config = PackageHostConfig::load(&config_path)?;
            let dist_addr: SocketAddr = format!("{}:{}", config.bind, config.port).parse()?;
            let ctrl_port = config.control_port()?;
            let ctrl_addr: SocketAddr =
                format!("{}:{}", config.control_gateway.bind, ctrl_port).parse()?;

            logger.banner(MachineBanner::capture(
                "rbe-lib:pkg-server",
                format!("dist={dist_addr} ctrl={ctrl_addr}"),
            ));

            let root_user =
                std::env::var("RBE_PKG_ROOT_USER").unwrap_or_else(|_| "root".to_string());
            let root_pass = std::env::var("RBE_PKG_ROOT_PASS")
                .or_else(|_| std::env::var("RBE_ADMIN_PASSWORD"))
                .unwrap_or_else(|_| {
                    logger.log(
                        LogLevel::Warn,
                        "lib.am",
                        "Neither RBE_PKG_ROOT_PASS nor RBE_ADMIN_PASSWORD is set; generated ephemeral one-time RootAdmin bootstrap password.",
                    );
                    rbe_package_server::generate_ephemeral_bootstrap_password()
                });

            let (state, bootstrap_token) =
                PackageHostState::open_or_bootstrap(config, &root_user, &root_pass)?;

            logger.log(
				LogLevel::Ok,
				"lib.pkg",
				format!("Serving package host via dep/lib on http://{dist_addr} (ctrl http://{ctrl_addr})"),
			);
            if let Some(tok) = bootstrap_token {
                logger.log(
                    LogLevel::Warn,
                    "lib.am",
                    format!("Bootstrap RootAdmin token: {tok}"),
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
        }
        "--idtid" => {
            let path = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(".rbe/machine.idtid.json"));
            let id = SealedMachineIdentity::load_or_create_once(
                &path,
                None,
                MachineTelemetry::default(),
            )?;
            println!(
                "{}",
                serde_json::to_string_pretty(&id.to_registered("local"))?
            );
        }
        _ => {
            eprintln!("dep/lib — internal RBE library binary (not for PATH)");
            eprintln!("  lib --pkg-server [package.host]   Run embedded Package Host");
            eprintln!("  lib --idtid [path]                Inspect/init machine IDTID");
        }
    }
    Ok(())
}

/// Resolve the requested internal subcommand mode from CLI arguments.
fn resolve_mode(args: &[String]) -> &str {
    args.first().map(|s| s.as_str()).unwrap_or("--help")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_mode_defaults_to_help_when_empty() {
        let args: Vec<String> = Vec::new();
        assert_eq!(resolve_mode(&args), "--help");
    }

    #[test]
    fn resolve_mode_selects_known_flags() {
        assert_eq!(resolve_mode(&["--pkg-server".to_string()]), "--pkg-server");
        assert_eq!(resolve_mode(&["--idtid".to_string()]), "--idtid");
    }
}
