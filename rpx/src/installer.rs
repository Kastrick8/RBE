//! Machine-wide `PATH` installer and portable archive planner for `/rpx/`.
//!
//! Installs `rpx` **machine-wide** (not per-user):
//! - Windows: `C:\Program Files\RBE\bin\rpx.exe` + system `HKLM` `Path` update.
//! - Linux / macOS / BSD: `/usr/local/bin/rpx` symlink/copy.
//! - Portable fallback: direct `.zip` / `.tar.gz` archive layout for OSes without an installer.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Target OS family for machine-wide `rpx` installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstallOs {
    Windows,
    Linux,
    MacOs,
    OtherUnix,
}

impl InstallOs {
    /// Detects the current host OS.
    pub fn current() -> Self {
        match std::env::consts::OS {
            "windows" => Self::Windows,
            "linux" => Self::Linux,
            "macos" => Self::MacOs,
            _ => Self::OtherUnix,
        }
    }
}

/// Deterministic machine-wide installation plan for `rpx`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineWideInstallPlan {
    pub os: InstallOs,
    pub install_dir: PathBuf,
    pub binary_path: PathBuf,
    pub requires_elevation: bool,
    pub path_registration_hint: String,
    pub portable_archive_ext: String,
}

impl MachineWideInstallPlan {
    /// Computes the canonical machine-wide installation paths for `os`.
    pub fn for_os(os: InstallOs) -> Self {
        match os {
            InstallOs::Windows => {
                let install_dir = PathBuf::from(r"C:\Program Files\RBE\bin");
                Self {
                    os,
                    binary_path: install_dir.join("rpx.exe"),
                    install_dir,
                    requires_elevation: true,
                    path_registration_hint:
                        r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment\Path"
                            .to_string(),
                    portable_archive_ext: "zip".to_string(),
                }
            }
            InstallOs::Linux | InstallOs::MacOs | InstallOs::OtherUnix => {
                let install_dir = PathBuf::from("/usr/local/bin");
                Self {
                    os,
                    binary_path: install_dir.join("rpx"),
                    install_dir,
                    requires_elevation: true,
                    path_registration_hint: "/usr/local/bin (already on system PATH)".to_string(),
                    portable_archive_ext: "tar.gz".to_string(),
                }
            }
        }
    }
}

/// Executes a machine-wide installation by copying `source_binary` into `plan.binary_path`.
pub fn execute_machine_wide_install(
    plan: &MachineWideInstallPlan,
    source_binary: &std::path::Path,
) -> std::io::Result<()> {
    std::fs::create_dir_all(&plan.install_dir)?;
    std::fs::copy(source_binary, &plan.binary_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&plan.binary_path)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&plan.binary_path, perms)?;
    }
    #[cfg(windows)]
    {
        let dir_str = plan.install_dir.to_string_lossy();
        let ps = format!(
			"$p=[Environment]::GetEnvironmentVariable('Path','Machine'); if($p -notlike '*{dir_str}*'){{ [Environment]::SetEnvironmentVariable('Path', ($p.TrimEnd(';')+';{dir_str}'), 'Machine') }}"
		);
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps])
            .status();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_install_plan_is_machine_wide() {
        let plan = MachineWideInstallPlan::for_os(InstallOs::Windows);
        assert!(plan.requires_elevation);
        assert_eq!(plan.install_dir, PathBuf::from(r"C:\Program Files\RBE\bin"));
        assert!(plan.path_registration_hint.contains("HKLM"));
    }

    #[test]
    fn unix_install_plan_targets_usr_local_bin() {
        let plan = MachineWideInstallPlan::for_os(InstallOs::Linux);
        assert_eq!(plan.binary_path, PathBuf::from("/usr/local/bin/rpx"));
        assert_eq!(plan.portable_archive_ext, "tar.gz");
    }
}
