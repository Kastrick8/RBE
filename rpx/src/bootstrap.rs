//! RBE binary acquisition & local source-compile bootstrapper (`/rpx/`).
//!
//! Allows `rpx` to either:
//! 1. Download prebuilt RBE release archives from GitHub Releases for the host target triple, OR
//! 2. Clone the RBE repository source and compile locally via `python3 build.py --full`.

use serde::{Deserialize, Serialize};

/// Default GitHub repository hosting RBE releases and source.
pub const DEFAULT_RBE_GITHUB_REPO: &str = "kastrick8/rbe";

/// Acquisition mode selected by the user when installing/updating RBE via `rpx`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RbeAcquireMode {
    /// Download prebuilt release archive from GitHub Releases.
    GithubRelease { repo: String, tag: String },
    /// Clone source and build locally using `build.py`.
    CompileFromSource { repo_url: String, git_ref: String },
}

/// Planned acquisition action returned by [`plan_rbe_acquisition`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RbeAcquisitionPlan {
    pub target_triple: String,
    pub mode: RbeAcquireMode,
    pub download_url: Option<String>,
    pub local_build_commands: Vec<String>,
}

/// Resolves the exact GitHub Release download URL or local compile steps for `target_triple`.
pub fn plan_rbe_acquisition(target_triple: &str, mode: RbeAcquireMode) -> RbeAcquisitionPlan {
    let archive_ext = if target_triple.contains("windows") {
        "zip"
    } else {
        "tar.gz"
    };

    match &mode.clone() {
        RbeAcquireMode::GithubRelease { repo, tag } => {
            let download_url = format!(
				"https://github.com/{repo}/releases/download/{tag}/rbe-{target_triple}.{archive_ext}"
			);
            RbeAcquisitionPlan {
                target_triple: target_triple.to_string(),
                mode,
                download_url: Some(download_url),
                local_build_commands: Vec::new(),
            }
        }
        RbeAcquireMode::CompileFromSource { repo_url, git_ref } => RbeAcquisitionPlan {
            target_triple: target_triple.to_string(),
            mode,
            download_url: None,
            local_build_commands: vec![
                format!("git clone --depth 1 --branch {git_ref} {repo_url} rbe-src"),
                format!("python3 rbe-src/build.py --full --target {target_triple}"),
            ],
        },
    }
}

/// Executes the planned RBE acquisition (downloads GitHub release archive or clones & builds locally).
pub async fn execute_rbe_acquisition(
    plan: &RbeAcquisitionPlan,
    dest_dir: &std::path::Path,
) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dest_dir)?;
    if let Some(ref url) = plan.download_url {
        let resp = reqwest::get(url).await?;
        if !resp.status().is_success() {
            return Err(format!("GitHub release download failed: HTTP {}", resp.status()).into());
        }
        let bytes = resp.bytes().await?;
        let ext = if plan.target_triple.contains("windows") {
            "zip"
        } else {
            "tar.gz"
        };
        let out_file = dest_dir.join(format!("rbe-{}.{ext}", plan.target_triple));
        std::fs::write(&out_file, &bytes)?;
        return Ok(out_file);
    }
    for cmd_line in &plan.local_build_commands {
        let parts: Vec<&str> = cmd_line.split_whitespace().collect();
        if let Some((prog, args)) = parts.split_first() {
            let status = std::process::Command::new(prog)
                .args(args)
                .current_dir(dest_dir)
                .status()?;
            if !status.success() {
                return Err(format!("local build command failed: {cmd_line}").into());
            }
        }
    }
    Ok(dest_dir.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_github_release_and_source_compile_plans() {
        let gh = plan_rbe_acquisition(
            "x86_64-pc-windows-msvc",
            RbeAcquireMode::GithubRelease {
                repo: DEFAULT_RBE_GITHUB_REPO.to_string(),
                tag: "v1.0.0".to_string(),
            },
        );
        assert_eq!(
			gh.download_url.as_deref(),
			Some("https://github.com/kastrick8/rbe/releases/download/v1.0.0/rbe-x86_64-pc-windows-msvc.zip")
		);

        let src = plan_rbe_acquisition(
            "x86_64-unknown-linux-gnu",
            RbeAcquireMode::CompileFromSource {
                repo_url: "https://github.com/kastrick8/rbe.git".to_string(),
                git_ref: "main".to_string(),
            },
        );
        assert_eq!(src.local_build_commands.len(), 2);
        assert!(src.local_build_commands[1].contains("build.py --full"));
    }
}
