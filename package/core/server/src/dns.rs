//! Domain linking & Cloudflare DNS API automation (`package/core/server`).
//!
//! Supports two paths for connecting a VM or server to a custom domain:
//! - **Manual DNS**: Generates exact `A` / `AAAA` and `_rbe-pkg-verify` `TXT` records
//!   for the user to paste into any registrar.
//! - **Cloudflare API**: Uses a least-privilege `Zone:DNS:Edit` token from an environment
//!   variable to call `POST https://api.cloudflare.com/client/v4/zones/{zone_id}/dns_records`
//!   for both the host `A`/`AAAA` record and Let's Encrypt DNS-01 `_acme-challenge` TXT records.

use reqwest::Client;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::host_config::{CloudflareDnsConfig, DnsProviderKind, DomainConfig};

/// One DNS record required to link a custom domain to this RBE Package Host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DnsRecordSpec {
    /// DNS record type (`"A"`, `"AAAA"`, or `"TXT"`).
    pub record_type: String,
    /// Full DNS name (e.g. `"pkg.example.com"` or `"_rbe-pkg-verify.pkg.example.com"`).
    pub name: String,
    /// Record value (IP address or verification token).
    pub content: String,
    /// TTL in seconds (`1` = Cloudflare Auto).
    pub ttl: u32,
    /// Cloudflare proxy status (`false` for TXT records).
    pub proxied: bool,
}

/// Complete DNS setup plan produced for a `DomainConfig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainLinkPlan {
    pub hostname: String,
    pub provider: DnsProviderKind,
    pub tls_strategy: String,
    pub records: Vec<DnsRecordSpec>,
}

/// Errors produced during DNS plan generation or Cloudflare API sync.
#[derive(Debug, Error)]
pub enum DnsError {
    #[error("domain {0:?} must specify at least publicIpv4 or publicIpv6")]
    MissingPublicIp(String),
    #[error("Cloudflare API token environment variable {0:?} is not set or empty")]
    MissingCloudflareTokenEnv(String),
    #[error("Cloudflare HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("Cloudflare API returned status {status}: {body}")]
    CloudflareApi { status: u16, body: String },
}

/// Builds the exact DNS records needed to link `domain` to this VM/server.
pub fn build_domain_link_plan(
    domain: &DomainConfig,
    verification_token: &str,
) -> Result<DomainLinkPlan, DnsError> {
    if domain.public_ipv4.is_none() && domain.public_ipv6.is_none() {
        return Err(DnsError::MissingPublicIp(domain.hostname.clone()));
    }

    let proxied = domain
        .cloudflare
        .as_ref()
        .map(|cf| cf.proxied)
        .unwrap_or(false);
    let mut records = Vec::new();

    if let Some(ref ipv4) = domain.public_ipv4 {
        records.push(DnsRecordSpec {
            record_type: "A".to_string(),
            name: domain.hostname.clone(),
            content: ipv4.clone(),
            ttl: if domain.dns_provider == DnsProviderKind::Cloudflare {
                1
            } else {
                300
            },
            proxied,
        });
    }
    if let Some(ref ipv6) = domain.public_ipv6 {
        records.push(DnsRecordSpec {
            record_type: "AAAA".to_string(),
            name: domain.hostname.clone(),
            content: ipv6.clone(),
            ttl: if domain.dns_provider == DnsProviderKind::Cloudflare {
                1
            } else {
                300
            },
            proxied,
        });
    }

    records.push(DnsRecordSpec {
        record_type: "TXT".to_string(),
        name: format!("_rbe-pkg-verify.{}", domain.hostname),
        content: format!("rbe-pkg-host={verification_token}"),
        ttl: 120,
        proxied: false,
    });

    Ok(DomainLinkPlan {
        hostname: domain.hostname.clone(),
        provider: domain.dns_provider,
        tls_strategy: domain.tls.clone(),
        records,
    })
}

/// Builds the `_acme-challenge` TXT record for Let's Encrypt DNS-01 TLS validation.
pub fn build_acme_dns01_record(hostname: &str, challenge_digest: &str) -> DnsRecordSpec {
    DnsRecordSpec {
        record_type: "TXT".to_string(),
        name: format!("_acme-challenge.{hostname}"),
        content: challenge_digest.to_string(),
        ttl: 120,
        proxied: false,
    }
}

/// Cloudflare Zones DNS API client (`POST /zones/{zone_id}/dns_records`).
pub struct CloudflareDnsClient {
    api_base: String,
    http: Client,
}

impl Default for CloudflareDnsClient {
    fn default() -> Self {
        Self {
            api_base: "https://api.cloudflare.com/client/v4".to_string(),
            http: Client::new(),
        }
    }
}

impl CloudflareDnsClient {
    /// Syncs a [`DnsRecordSpec`] into Cloudflare using the token from `cf.api_token_env`.
    pub async fn create_dns_record(
        &self,
        cf: &CloudflareDnsConfig,
        record: &DnsRecordSpec,
    ) -> Result<(), DnsError> {
        let token = std::env::var(&cf.api_token_env)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| DnsError::MissingCloudflareTokenEnv(cf.api_token_env.clone()))?;

        let url = format!("{}/zones/{}/dns_records", self.api_base, cf.zone_id);
        let body = serde_json::json!({
            "type": record.record_type,
            "name": record.name,
            "content": record.content,
            "ttl": record.ttl,
            "proxied": record.proxied,
        });

        let resp = self
            .http
            .post(url)
            .bearer_auth(token)
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(DnsError::CloudflareApi { status, body: text });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_cloudflare_a_aaaa_and_verify_txt_records() {
        let domain = DomainConfig {
            hostname: "pkg.example.com".to_string(),
            public_ipv4: Some("203.0.113.10".to_string()),
            public_ipv6: Some("2001:db8::10".to_string()),
            dns_provider: DnsProviderKind::Cloudflare,
            cloudflare: Some(CloudflareDnsConfig {
                zone_id: "zone-abc".to_string(),
                api_token_env: "RBE_CF_DNS_TOKEN".to_string(),
                proxied: true,
            }),
            tls: "acme-dns01".to_string(),
        };

        let plan = build_domain_link_plan(&domain, "tok123").unwrap();
        assert_eq!(plan.records.len(), 3);
        assert_eq!(plan.records[0].record_type, "A");
        assert!(plan.records[0].proxied);
        assert_eq!(plan.records[2].name, "_rbe-pkg-verify.pkg.example.com");
        assert!(!plan.records[2].proxied);

        let acme = build_acme_dns01_record("pkg.example.com", "digest-xyz");
        assert_eq!(acme.name, "_acme-challenge.pkg.example.com");
    }
}
