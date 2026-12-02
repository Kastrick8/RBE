//! `rpx` standalone CLI entrypoint wired to `rbe-logger` and `package/core/*`.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use engine_global_idtid::{IdtidTransportPolicy, MachineTelemetry, SealedMachineIdentity};
use package_client::{ClientPackageConfig, ClientRegistryTarget, PackageClient};
use rbe_logger::{LogLevel, LoggerClient, MachineBanner};
use rbe_package_downloader::{DownloadRequest, PackageDownloader};
use rbe_rpx_cli::{
    plan_rbe_acquisition, InstallOs, MachineWideInstallPlan, RbeAcquireMode,
    DEFAULT_RBE_GITHUB_REPO,
};
use url::Url;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let logger = LoggerClient::start(None, true);
    logger.banner(MachineBanner::capture("rpx-cli", "machine-wide"));

    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");

    match cmd {
        "self-install" => {
            let plan = MachineWideInstallPlan::for_os(InstallOs::current());
            let apply = args.iter().any(|a| a == "--apply");
            logger.log(
                LogLevel::Init,
                "rpx.inst",
                format!(
                    "Machine-wide install target: {} (PATH: {})",
                    plan.binary_path.display(),
                    plan.path_registration_hint
                ),
            );
            if apply {
                let exe = std::env::current_exe()?;
                rbe_rpx_cli::execute_machine_wide_install(&plan, &exe)?;
                logger.log(
                    LogLevel::Ok,
                    "rpx.inst",
                    format!("Installed rpx to {}", plan.binary_path.display()),
                );
            }
            println!("{}", serde_json::to_string_pretty(&plan)?);
        }
        "start" => {
            let bin = if cfg!(windows) {
                "backend.exe"
            } else {
                "backend"
            };
            logger.log(
                LogLevel::Init,
                "rpx.run",
                format!("Launching RBE runtime ({bin})"),
            );
            let status = std::process::Command::new(bin).args(&args[1..]).status()?;
            std::process::exit(status.code().unwrap_or(1));
        }
        "lsp" => {
            let bin = if cfg!(windows) {
                "rel-lsp.exe"
            } else {
                "rel-lsp"
            };
            let status = std::process::Command::new(bin).args(&args[1..]).status()?;
            std::process::exit(status.code().unwrap_or(1));
        }
        "install-rbe" => {
            let from_source = args.iter().any(|a| a == "--from-source");
            let target = args
                .windows(2)
                .find(|w| w[0] == "--target")
                .map(|w| w[1].clone())
                .unwrap_or_else(|| {
                    format!(
                        "{}-unknown-{}",
                        std::env::consts::ARCH,
                        std::env::consts::OS
                    )
                });
            let mode = if from_source {
                RbeAcquireMode::CompileFromSource {
                    repo_url: format!("https://github.com/{DEFAULT_RBE_GITHUB_REPO}.git"),
                    git_ref: "main".to_string(),
                }
            } else {
                RbeAcquireMode::GithubRelease {
                    repo: DEFAULT_RBE_GITHUB_REPO.to_string(),
                    tag: "latest".to_string(),
                }
            };
            let plan = plan_rbe_acquisition(&target, mode);
            logger.log(
                LogLevel::Pkg,
                "rpx.rbe",
                format!("Planned RBE acquisition for {target}"),
            );
            println!("{}", serde_json::to_string_pretty(&plan)?);
        }
        "init-client" => {
            let id_path = PathBuf::from(".rbe/machine.idtid.json");
            let id = SealedMachineIdentity::load_or_create_once(
                &id_path,
                None,
                MachineTelemetry::default(),
            )?;
            logger.log(
                LogLevel::Init,
                "pkg.cli",
                format!("Initializing packaging client (idtid: {})", id.idtid),
            );
            let manifest = PathBuf::from("package.rbe.json");
            if manifest.exists() {
                let cfg = ClientPackageConfig::load(&manifest)?;
                logger.log(
                    LogLevel::Ok,
                    "pkg.cli",
                    format!(
                        "Loaded {}@{} (default registry: {})",
                        cfg.name, cfg.version, cfg.registry.url
                    ),
                );
            }
        }
        "download" => {
            let package = args
                .get(1)
                .ok_or("usage: rpx download <package> <version> [--registry <url>]")?;
            let version = args
                .get(2)
                .ok_or("usage: rpx download <package> <version> [--registry <url>]")?;
            let registry_url = args
                .windows(2)
                .find(|w| w[0] == "--registry")
                .map(|w| w[1].clone())
                .unwrap_or_else(|| package_client::DEFAULT_GLOBAL_REGISTRY.to_string());
            let allow_local = args.iter().any(|a| a == "--allow-insecure-local");

            let id = SealedMachineIdentity::load_or_create_once(
                &PathBuf::from(".rbe/machine.idtid.json"),
                None,
                MachineTelemetry::default(),
            )?;
            let target = ClientRegistryTarget {
                url: registry_url,
                auth_token_env: Some("RPX_AUTH_TOKEN".to_string()),
                allow_insecure_loopback: allow_local,
            };
            let client = PackageClient::new(&target, id.clone())?;
            let release = client.fetch_package_release(package, version).await?;

            let downloader = PackageDownloader::new(
                PathBuf::from(".cache/rbe/packages"),
                id,
                IdtidTransportPolicy {
                    allow_insecure_loopback: allow_local,
                },
            )?;
            let outcome = downloader
                .download_with_logger(
                    &DownloadRequest {
                        package: release.package,
                        version: release.version,
                        artifact_url: Url::parse(&release.artifact_url)?,
                        expected_sha256: release.artifact_sha256,
                        expected_size: release.artifact_size,
                        bearer_token: std::env::var("RPX_AUTH_TOKEN").ok(),
                    },
                    &logger,
                )
                .await?;
            logger.log(
                LogLevel::Ok,
                "pkg.cli",
                format!("Cached at {}", outcome.final_path.display()),
            );
        }
        _ => {
            println!("rpx — Standalone RBE Package & Runtime CLI");
            println!("  rpx self-install                          Show/run machine-wide PATH install plan");
            println!("  rpx install-rbe [--from-source]           Download RBE from GitHub or compile locally");
            println!("  rpx init-client                           Initialize IDTID & verify package.rbe.json");
            println!("  rpx download <pkg> <ver> [--registry U]   Download & verify package with live frame logs");
        }
    }

    Ok(())
}
