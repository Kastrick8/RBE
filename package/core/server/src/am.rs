//! Hardcoded, permission-driven Account Management (AM) cycle (`package/core/server`).
//!
//! Enforces a strict two-stage security pipeline on every protected request:
//! 1. **Authentication (`AuthN`)**: Verifies bearer token identity, account enabled state,
//!    and optional `IDTID` machine pinning.
//! 2. **Authorization (`AuthZ`)**: Verifies compile-time hardcoded [`Permissions`] bitflags
//!    ONLY after Authentication succeeds.
//!
//! **TRUSTED-USER elevation model** (like Windows `TrustedInstaller`):
//! - `RolePreset::TrustedUser` is RBE's internal system privilege level required for
//!   mutating sealed `rbe.sys.pkg-server.am` account/permission records.
//! - Even the default `RootAdmin` account MUST explicitly authenticate (login) and elevate
//!   into a `TRUSTED-USER` session before creating accounts or modifying permissions.

use std::collections::BTreeMap;

use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Compile-time hardcoded permission bitflags (never arbitrary strings).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Permissions(pub u32);

impl Permissions {
    /// Read package index & download `.rbe.zip` archives on private hosts.
    pub const PKG_READ: Self = Self(1 << 0);
    /// Publish/upload `.rbe.zip` packages via the Control Gateway.
    pub const PKG_PUBLISH: Self = Self(1 << 1);
    /// Yank or unpublish package versions.
    pub const PKG_YANK: Self = Self(1 << 2);
    /// Manage IP and `IDTID` allowlists/denylists.
    pub const NET_ACL: Self = Self(1 << 3);
    /// Manage domain DNS records and Cloudflare sync.
    pub const DNS_MANAGE: Self = Self(1 << 4);
    /// Create/disable accounts, edit permissions, and issue/revoke tokens.
    pub const AM_MANAGE: Self = Self(1 << 5);
    /// Internal `TRUSTED-USER` privilege required to mutate sealed `rbe.sys.pkg-server.am`.
    pub const TRUSTED_INTERNAL: Self = Self(1 << 6);

    /// Standard `RootAdmin` operational permissions (must login-elevate for `TRUSTED_INTERNAL`).
    pub const ROOT_ADMIN_BASE: Self = Self(
        Self::PKG_READ.0
            | Self::PKG_PUBLISH.0
            | Self::PKG_YANK.0
            | Self::NET_ACL.0
            | Self::DNS_MANAGE.0
            | Self::AM_MANAGE.0,
    );

    /// Full `TRUSTED-USER` internal permissions.
    pub const TRUSTED_ALL: Self = Self(Self::ROOT_ADMIN_BASE.0 | Self::TRUSTED_INTERNAL.0);

    /// Combines two permission sets.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns `true` if `self` contains every bit in `required`.
    pub const fn contains(self, required: Self) -> bool {
        (self.0 & required.0) == required.0
    }
}

/// Hardcoded built-in role presets mapped deterministically to [`Permissions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RolePreset {
    /// Internal RBE system account level (obtained only via authenticated elevation).
    TrustedUser,
    RootAdmin,
    Maintainer,
    Publisher,
    Reader,
    CiBot,
}

impl RolePreset {
    /// Returns the hardcoded permission bitmask for this role.
    pub const fn permissions(self) -> Permissions {
        match self {
            Self::TrustedUser => Permissions::TRUSTED_ALL,
            Self::RootAdmin => Permissions::ROOT_ADMIN_BASE,
            Self::Maintainer => Permissions(
                Permissions::PKG_READ.0
                    | Permissions::PKG_PUBLISH.0
                    | Permissions::PKG_YANK.0
                    | Permissions::NET_ACL.0,
            ),
            Self::Publisher => Permissions(Permissions::PKG_READ.0 | Permissions::PKG_PUBLISH.0),
            Self::Reader => Permissions::PKG_READ,
            Self::CiBot => Permissions(Permissions::PKG_READ.0 | Permissions::PKG_PUBLISH.0),
        }
    }
}

/// Stored account record inside `rbe.sys.pkg-server.am`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRecord {
    pub username: String,
    pub role: RolePreset,
    pub permissions: Permissions,
    pub password_salt_hex: String,
    pub password_hash_hex: String,
    /// Optional `IDTID` machine pin (e.g. for `CiBot` or locked-down admins).
    pub pinned_idtid: Option<String>,
    pub enabled: bool,
}

/// Issued bearer token bound to an account (and optionally elevated to `TRUSTED-USER`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenRecord {
    pub token_sha256: String,
    pub username: String,
    pub pinned_idtid: Option<String>,
    /// True only when `RootAdmin` explicitly logged in to elevate to `TRUSTED-USER`.
    pub trusted_user_elevated: bool,
    pub revoked: bool,
}

/// Serializable snapshot sealed inside `rbe.sys.pkg-server.am/accounts.am.sealed`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AmStoreSnapshot {
    pub accounts: BTreeMap<String, AccountRecord>,
    pub tokens: BTreeMap<String, TokenRecord>,
}

/// Authenticated principal returned after Stage 1 (`AuthN`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedPrincipal {
    pub username: String,
    pub role: RolePreset,
    pub permissions: Permissions,
    pub is_trusted_user_session: bool,
}

/// Errors produced by the AM `AuthN -> AuthZ` pipeline.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum AmError {
    #[error("authentication failed: missing or invalid bearer token")]
    Unauthenticated,
    #[error("authentication failed: account {0:?} is disabled")]
    AccountDisabled(String),
    #[error("authentication failed: token/account is pinned to a different machine IDTID")]
    IdtidPinMismatch,
    #[error(
        "authorization denied: account {username:?} lacks required permission mask 0x{required:x}"
    )]
    Forbidden { username: String, required: u32 },
    #[error("TRUSTED-USER elevation requires logging in with a RootAdmin account")]
    TrustedElevationDenied,
    #[error("cannot create an external account with internal TrustedUser role")]
    CannotCreateTrustedUser,
    #[error("account {0:?} already exists")]
    AccountAlreadyExists(String),
    #[error("account {0:?} not found")]
    AccountNotFound(String),
}

/// Hardcoded Account Management (AM) engine owned by the Control Gateway.
#[derive(Debug, Clone, Default)]
pub struct AccountManager {
    accounts: BTreeMap<String, AccountRecord>,
    tokens: BTreeMap<String, TokenRecord>,
}

impl AccountManager {
    /// Bootstraps a fresh AM store with a `RootAdmin` account and returns its base token.
    ///
    /// Note: To mutate `rbe.sys.pkg-server.am` at `TRUSTED-USER` level, `RootAdmin` must
    /// explicitly log in via [`Self::login_elevate_trusted_user`].
    pub fn bootstrap_root_admin(username: &str, password: &str) -> (Self, String) {
        let mut am = Self::default();
        am.create_account_internal(username, password, RolePreset::RootAdmin, None)
            .expect("fresh root admin creation");
        let token = am
            .issue_token(username, None, false)
            .expect("root admin bootstrap token");
        (am, token)
    }

    /// Restores an [`AccountManager`] from a verified `rbe.sys.pkg-server.am` snapshot.
    pub fn from_snapshot(snapshot: AmStoreSnapshot) -> Self {
        Self {
            accounts: snapshot.accounts,
            tokens: snapshot.tokens,
        }
    }

    /// Exports the current AM state to be cryptographically sealed in `rbe.sys.pkg-server.am`.
    pub fn export_snapshot(&self) -> AmStoreSnapshot {
        AmStoreSnapshot {
            accounts: self.accounts.clone(),
            tokens: self.tokens.clone(),
        }
    }

    /// Authenticates a `RootAdmin` via username + password and issues a `TRUSTED-USER` elevated token.
    pub fn login_elevate_trusted_user(
        &mut self,
        username: &str,
        password: &str,
        pinned_idtid: Option<String>,
    ) -> Result<String, AmError> {
        let account = self
            .accounts
            .get(username)
            .ok_or(AmError::Unauthenticated)?;
        if !account.enabled {
            return Err(AmError::AccountDisabled(username.to_string()));
        }
        if account.role != RolePreset::RootAdmin {
            return Err(AmError::TrustedElevationDenied);
        }
        let expected = hash_salted_password(&account.password_salt_hex, password);
        if !constant_time_eq(expected.as_bytes(), account.password_hash_hex.as_bytes()) {
            return Err(AmError::Unauthenticated);
        }
        self.issue_token(username, pinned_idtid, true)
    }

    /// Creates a new account (requires `AM_MANAGE | TRUSTED_INTERNAL` via `TRUSTED-USER` session).
    pub fn create_account(
        &mut self,
        actor: &AuthenticatedPrincipal,
        username: &str,
        password: &str,
        role: RolePreset,
        pinned_idtid: Option<String>,
    ) -> Result<(), AmError> {
        require_permission(
            actor,
            Permissions::AM_MANAGE.union(Permissions::TRUSTED_INTERNAL),
        )?;
        if role == RolePreset::TrustedUser {
            return Err(AmError::CannotCreateTrustedUser);
        }
        self.create_account_internal(username, password, role, pinned_idtid)
    }

    fn create_account_internal(
        &mut self,
        username: &str,
        password: &str,
        role: RolePreset,
        pinned_idtid: Option<String>,
    ) -> Result<(), AmError> {
        if self.accounts.contains_key(username) {
            return Err(AmError::AccountAlreadyExists(username.to_string()));
        }
        let mut salt = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut salt);
        let password_salt_hex = hex::encode(salt);
        let password_hash_hex = hash_salted_password(&password_salt_hex, password);

        self.accounts.insert(
            username.to_string(),
            AccountRecord {
                username: username.to_string(),
                role,
                permissions: role.permissions(),
                password_salt_hex,
                password_hash_hex,
                pinned_idtid,
                enabled: true,
            },
        );
        Ok(())
    }

    /// Verifies username/password credentials and issues a standard non-elevated bearer token.
    pub fn login_with_password(
        &mut self,
        username: &str,
        password: &str,
        pinned_idtid: Option<String>,
    ) -> Result<String, AmError> {
        let account = self
            .accounts
            .get(username)
            .ok_or(AmError::Unauthenticated)?;
        if !account.enabled {
            return Err(AmError::AccountDisabled(username.to_string()));
        }
        let expected = hash_salted_password(&account.password_salt_hex, password);
        if !constant_time_eq(expected.as_bytes(), account.password_hash_hex.as_bytes()) {
            return Err(AmError::Unauthenticated);
        }
        self.issue_token(username, pinned_idtid, false)
    }

    /// Issues a new opaque bearer token for an existing account.
    pub fn issue_token(
        &mut self,
        username: &str,
        pinned_idtid: Option<String>,
        trusted_user_elevated: bool,
    ) -> Result<String, AmError> {
        if !self.accounts.contains_key(username) {
            return Err(AmError::AccountNotFound(username.to_string()));
        }
        let mut raw = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut raw);
        let prefix = if trusted_user_elevated {
            "rbe_trusted_"
        } else {
            "rbe_tok_"
        };
        let plaintext = format!("{prefix}{}", hex::encode(raw));
        let digest = sha256_hex(plaintext.as_bytes());
        self.tokens.insert(
            digest.clone(),
            TokenRecord {
                token_sha256: digest,
                username: username.to_string(),
                pinned_idtid,
                trusted_user_elevated,
                revoked: false,
            },
        );
        Ok(plaintext)
    }

    /// Stage 1 (`AuthN`): Authenticates a bearer token and verifies optional `IDTID` pinning.
    pub fn authenticate(
        &self,
        bearer_token: &str,
        presented_idtid: Option<&str>,
    ) -> Result<AuthenticatedPrincipal, AmError> {
        let digest = sha256_hex(bearer_token.as_bytes());
        let token = self.tokens.get(&digest).ok_or(AmError::Unauthenticated)?;
        if token.revoked {
            return Err(AmError::Unauthenticated);
        }
        let account = self
            .accounts
            .get(&token.username)
            .ok_or(AmError::Unauthenticated)?;
        if !account.enabled {
            return Err(AmError::AccountDisabled(account.username.clone()));
        }

        for pin in [&account.pinned_idtid, &token.pinned_idtid] {
            if let Some(expected_idtid) = pin {
                if presented_idtid != Some(expected_idtid.as_str()) {
                    return Err(AmError::IdtidPinMismatch);
                }
            }
        }

        let effective_permissions = if token.trusted_user_elevated {
            account.permissions.union(Permissions::TRUSTED_INTERNAL)
        } else {
            account.permissions
        };

        Ok(AuthenticatedPrincipal {
            username: account.username.clone(),
            role: if token.trusted_user_elevated {
                RolePreset::TrustedUser
            } else {
                account.role
            },
            permissions: effective_permissions,
            is_trusted_user_session: token.trusted_user_elevated,
        })
    }

    /// Stage 1 (`AuthN`) followed strictly by Stage 2 (`AuthZ`).
    pub fn authenticate_and_authorize(
        &self,
        bearer_token: &str,
        presented_idtid: Option<&str>,
        required: Permissions,
    ) -> Result<AuthenticatedPrincipal, AmError> {
        let principal = self.authenticate(bearer_token, presented_idtid)?;
        require_permission(&principal, required)?;
        Ok(principal)
    }
}

/// Stage 2 (`AuthZ`): Verifies an already-authenticated principal holds `required` permissions.
pub fn require_permission(
    principal: &AuthenticatedPrincipal,
    required: Permissions,
) -> Result<(), AmError> {
    if principal.permissions.contains(required) {
        Ok(())
    } else {
        Err(AmError::Forbidden {
            username: principal.username.clone(),
            required: required.0,
        })
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn hash_salted_password(salt_hex: &str, password: &str) -> String {
    let mut buf = format!("rbe.am.v1:{salt_hex}:{password}").into_bytes();
    for _ in 0..10_000 {
        let mut h = Sha256::new();
        h.update(&buf);
        buf = h.finalize().to_vec();
    }
    hex::encode(buf)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_admin_must_login_elevate_to_trusted_user_for_am_mutations() {
        let (mut am, base_root_token) =
            AccountManager::bootstrap_root_admin("root", "super-secret");
        let base_root = am.authenticate(&base_root_token, None).unwrap();
        assert!(!base_root.is_trusted_user_session);

        // Base RootAdmin token WITHOUT TRUSTED-USER elevation is denied AM creation
        assert!(matches!(
            am.create_account(&base_root, "ci-bot", "ci-pass", RolePreset::CiBot, None),
            Err(AmError::Forbidden { .. })
        ));

        // Logging in elevates RootAdmin into a TRUSTED-USER session
        let trusted_token = am
            .login_elevate_trusted_user("root", "super-secret", None)
            .unwrap();
        let trusted = am
            .authenticate_and_authorize(
                &trusted_token,
                None,
                Permissions::AM_MANAGE.union(Permissions::TRUSTED_INTERNAL),
            )
            .unwrap();
        assert!(trusted.is_trusted_user_session);
        assert_eq!(trusted.role, RolePreset::TrustedUser);

        am.create_account(
            &trusted,
            "ci-bot",
            "ci-pass",
            RolePreset::CiBot,
            Some("idtid_pinned_machine".to_string()),
        )
        .unwrap();

        let ci_token = am.login_with_password("ci-bot", "ci-pass", None).unwrap();
        assert_eq!(
            am.authenticate_and_authorize(&ci_token, Some("idtid_wrong"), Permissions::PKG_PUBLISH),
            Err(AmError::IdtidPinMismatch)
        );
        am.authenticate_and_authorize(
            &ci_token,
            Some("idtid_pinned_machine"),
            Permissions::PKG_PUBLISH,
        )
        .unwrap();
    }
}
