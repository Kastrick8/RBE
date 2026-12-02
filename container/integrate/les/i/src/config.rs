//! `settings.json` `"les"` group schema, `^^` generation version parser, and
//! `.module` / `.service` source auto-detection.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Top-level `"les"` configuration group in `settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LesSettings {
    /// Master switch (`les.enable`). Must be `true` to run LES startup hydration.
    #[serde(default)]
    pub enable: bool,
    /// When `true`, scanning `.module` / `.service` sources for JS/TS/Python/script
    /// usage auto-enables LES in `settings.json` and requests a clean relaunch.
    #[serde(default = "default_true")]
    pub auto_detect: bool,
    /// Managed LES runtime cache namespace (default `rbe.sys.les`).
    #[serde(default = "default_les_ns")]
    pub cache_namespace: String,
    /// Managed Language Cache namespace (default `rbe.sys.les.lc`).
    #[serde(default = "default_lc_ns")]
    pub language_cache_namespace: String,
    /// Explicit language requirements (`les.scripter.language-to-have`).
    #[serde(default)]
    pub scripter: LesScripterSettings,
    /// Language Cache performance & compression policy.
    #[serde(default)]
    pub language_cache: LesLanguageCacheSettings,
}

impl Default for LesSettings {
    fn default() -> Self {
        Self {
            enable: false,
            auto_detect: true,
            cache_namespace: default_les_ns(),
            language_cache_namespace: default_lc_ns(),
            scripter: LesScripterSettings::default(),
            language_cache: LesLanguageCacheSettings::default(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LesScripterSettings {
    /// List of required languages or version specs, e.g. `["nodejs:24.x.x^^", "python", "cython"]`.
    #[serde(default, rename = "language-to-have")]
    pub language_to_have: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LesLanguageCacheSettings {
    #[serde(default = "default_zstd")]
    pub compression: String,
    #[serde(default = "default_true")]
    pub warm_workers: bool,
    #[serde(default = "default_true")]
    pub v8_compile_cache: bool,
}

impl Default for LesLanguageCacheSettings {
    fn default() -> Self {
        Self {
            compression: default_zstd(),
            warm_workers: true,
            v8_compile_cache: true,
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_les_ns() -> String {
    "rbe.sys.les".to_string()
}
fn default_lc_ns() -> String {
    "rbe.sys.les.lc".to_string()
}
fn default_zstd() -> String {
    "zstd".to_string()
}

/// Supported language keys inside `les.scripter.language-to-have`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RequestedLanguage {
    NodeJs,
    BunJs,
    Python,
    PyPy,
    Cython,
    Codon,
}

impl RequestedLanguage {
    pub fn parse(raw: &str) -> Result<Self, LesConfigError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "node" | "nodejs" | "js" => Ok(Self::NodeJs),
            "bun" | "bunjs" | "ts" => Ok(Self::BunJs),
            "python" | "py" | "cpython" => Ok(Self::Python),
            "pypy" => Ok(Self::PyPy),
            "cython" => Ok(Self::Cython),
            "codon" => Ok(Self::Codon),
            "rust" | "rbe.sys.rust" => Err(LesConfigError::RemovedLanguage(raw.to_string())),
            other => Err(LesConfigError::UnknownLanguage(other.to_string())),
        }
    }

    pub const fn cache_key(self) -> &'static str {
        match self {
            Self::NodeJs => "nodejs",
            Self::BunJs => "bunjs",
            Self::Python => "python",
            Self::PyPy => "pypy",
            Self::Cython => "cython",
            Self::Codon => "codon",
        }
    }
}

/// Version constraint parsed from entries like `"nodejs:24.x.x^^"` or `"python:3.12.7"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum VersionSpec {
    /// Latest host-supported release (bare language name, e.g. `"nodejs"`).
    AnySupported,
    /// Generation-rolling constraint (`"24.x.x^^"`): stay on major generation 24
    /// and track the newest host-supported release on that line.
    GenerationLatest { major: u32 },
    /// Exact pinned version (e.g. `"24.2.0"` or `"3.12.7"`).
    Exact(String),
}

/// Parsed entry from `les.scripter.language-to-have`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageSpec {
    pub language: RequestedLanguage,
    pub version: VersionSpec,
}

impl LanguageSpec {
    /// Parses a `language-to-have` entry such as `"nodejs:24.x.x^^"`, `"python"`, or `"cython"`.
    pub fn parse(raw: &str) -> Result<Self, LesConfigError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(LesConfigError::EmptyLanguageSpec);
        }
        let (lang_part, ver_part) = match trimmed.split_once(':') {
            Some((l, v)) => (l, Some(v.trim())),
            None => (trimmed, None),
        };
        let language = RequestedLanguage::parse(lang_part)?;
        let version = match ver_part {
            None | Some("") | Some("latest") => VersionSpec::AnySupported,
            Some(spec) if spec.ends_with("^^") => {
                let stem = spec.trim_end_matches("^^");
                let major_str = stem
                    .split('.')
                    .next()
                    .ok_or_else(|| LesConfigError::InvalidVersionSpec(spec.to_string()))?;
                let major = major_str
                    .parse::<u32>()
                    .map_err(|_| LesConfigError::InvalidVersionSpec(spec.to_string()))?;
                VersionSpec::GenerationLatest { major }
            }
            Some(exact) => {
                if !exact
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
                {
                    return Err(LesConfigError::InvalidVersionSpec(exact.to_string()));
                }
                VersionSpec::Exact(exact.to_string())
            }
        };
        Ok(Self { language, version })
    }
}

/// Source unit type scanned for LES usage (`.module` and `.service`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceUnitKind {
    Module,
    Service,
}

/// Result of checking `LesSettings` against discovered `.module` / `.service` sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoEnableDecision {
    /// LES is already enabled; proceed directly to startup hydration.
    AlreadyEnabled,
    /// LES is disabled and no `.module`/`.service` source uses LES.
    NotNeeded,
    /// LES was disabled, but `.module`/`.service` sources require these languages:
    /// backend should set `les.enable = true` in `settings.json` and cleanly relaunch.
    EnableAndRelaunch { detected: Vec<RequestedLanguage> },
}

/// Scans `.module` and `.service` source texts to detect LES language usage.
pub fn evaluate_auto_enable(
    settings: &LesSettings,
    sources: &[(SourceUnitKind, &str)],
) -> AutoEnableDecision {
    if settings.enable {
        return AutoEnableDecision::AlreadyEnabled;
    }
    if !settings.auto_detect {
        return AutoEnableDecision::NotNeeded;
    }

    let mut detected = BTreeSet::new();
    for &(_kind, body) in sources {
        if body.contains(".js\"") || body.contains(".mjs\"") || body.contains(".cjs\"") {
            detected.insert(RequestedLanguage::NodeJs);
        }
        if body.contains(".ts\"") || body.contains(".mts\"") || body.contains(".cts\"") {
            detected.insert(RequestedLanguage::BunJs);
        }
        if body.contains(".py\"") {
            detected.insert(RequestedLanguage::Python);
        }
        if body.contains("runPyPy(") || body.contains("run_pypy(") {
            detected.insert(RequestedLanguage::PyPy);
        }
        if body.contains("runCodon(") || body.contains("run_codon(") {
            detected.insert(RequestedLanguage::Codon);
        }
    }

    if detected.is_empty() {
        AutoEnableDecision::NotNeeded
    } else {
        AutoEnableDecision::EnableAndRelaunch {
            detected: detected.into_iter().collect(),
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LesConfigError {
    #[error("empty language specification in les.scripter.language-to-have")]
    EmptyLanguageSpec,
    #[error("language {0:?} was removed from LES")]
    RemovedLanguage(String),
    #[error("unknown LES language {0:?}")]
    UnknownLanguage(String),
    #[error("invalid LES version spec {0:?}")]
    InvalidVersionSpec(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_generation_rolling_caret_syntax() {
        let spec = LanguageSpec::parse("nodejs:24.x.x^^").unwrap();
        assert_eq!(spec.language, RequestedLanguage::NodeJs);
        assert_eq!(spec.version, VersionSpec::GenerationLatest { major: 24 });

        let cy = LanguageSpec::parse("cython").unwrap();
        assert_eq!(cy.language, RequestedLanguage::Cython);
        assert_eq!(cy.version, VersionSpec::AnySupported);
    }

    #[test]
    fn auto_detects_nodejs_in_module_and_requests_relaunch() {
        let settings = LesSettings::default();
        let decision = evaluate_auto_enable(
            &settings,
            &[(
                SourceUnitKind::Module,
                r#"script.run("$$/jobs/resize.js");"#,
            )],
        );
        assert_eq!(
            decision,
            AutoEnableDecision::EnableAndRelaunch {
                detected: vec![RequestedLanguage::NodeJs],
            }
        );
    }
}
