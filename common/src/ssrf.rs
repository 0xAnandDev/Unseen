//! Outbound SSRF protection for partner webhook URLs.
//!
//! Validates partner webhook URLs both at registration time and immediately before sending:
//! - Requires `https://` by default (plaintext `http://` requires `ALLOW_INSECURE_PARTNER_URLS=true`
//!   or an explicitly allowlisted internal host).
//! - Rejects userinfo (`@`), backslashes, fragments, control chars, and obfuscated numeric IPs.
//! - Resolves DNS and rejects loopback, link-local / cloud metadata (`169.254.169.254`),
//!   RFC 1918 private networks, CGNAT (`100.64.0.0/10`), multicast, unspecified, and IPv6 ULA
//!   (`fc00::/7`) unless the host is explicitly listed in `ALLOWED_INTERNAL_PARTNER_HOSTS`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

#[derive(Debug, Clone, Default)]
pub struct SsrfPolicy {
    /// Explicit lowercase hostnames or literal IPs allowed to use private/loopback addresses
    /// (e.g. `mock-platform.railway.internal`, `mock-platform`, `localhost`).
    pub allow_internal_hosts: Vec<String>,
    /// Allow `http://` scheme for non-allowlisted URLs (default `false`; tests/local dev only).
    pub allow_insecure_urls: bool,
}

impl SsrfPolicy {
    /// Read `ALLOWED_INTERNAL_PARTNER_HOSTS` and `ALLOW_INSECURE_PARTNER_URLS`.
    pub fn from_env() -> Self {
        let allow_internal_hosts = std::env::var("ALLOWED_INTERNAL_PARTNER_HOSTS")
            .unwrap_or_default()
            .split(',')
            .map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|h| !h.is_empty())
            .collect();
        let allow_insecure_urls = matches!(
            std::env::var("ALLOW_INSECURE_PARTNER_URLS")
                .ok()
                .map(|v| v.trim().to_ascii_lowercase())
                .as_deref(),
            Some("true" | "1" | "yes")
        );
        SsrfPolicy {
            allow_internal_hosts,
            allow_insecure_urls,
        }
    }

    pub fn is_allowlisted(&self, host: &str) -> bool {
        let normalized = host
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        self.allow_internal_hosts.iter().any(|h| h == &normalized)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub normalized: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedTarget {
    pub url: String,
    pub host: String,
    pub port: u16,
    pub pinned_addr: SocketAddr,
    pub allowlisted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SsrfError {
    #[error("invalid webhook URL: {0}")]
    InvalidUrl(String),
    #[error("insecure URL scheme is not allowed; use https://")]
    InsecureScheme,
    #[error("webhook host resolves to a blocked IP address ({0})")]
    BlockedIp(IpAddr),
    #[error("webhook host could not be resolved: {0}")]
    Dns(String),
}

/// True for loopback, private (RFC 1918), link-local/metadata, CGNAT, multicast, unspecified,
/// reserved IPv4, and IPv6 ULA (`fc00::/7`) or mapped blocked IPv4 addresses.
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => is_blocked_v6(v6),
    }
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || o[0] == 0
        // CGNAT 100.64.0.0/10
        || (o[0] == 100 && (64..=127).contains(&o[1]))
        // Reserved 240.0.0.0/4
        || o[0] >= 240
}

fn is_blocked_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_v4(v4);
    }
    let s = ip.segments();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        // ULA fc00::/7
        || (s[0] & 0xfe00) == 0xfc00
        // Link-local fe80::/10
        || (s[0] & 0xffc0) == 0xfe80
}

/// Reject decimal, octal, or hex obfuscated IPv4 notations like `2130706433` or `0x7f000001`.
fn looks_like_obfuscated_ipv4(host: &str) -> bool {
    if host.parse::<Ipv4Addr>().is_ok() {
        return false;
    }
    if host.starts_with("0x") || host.starts_with("0X") {
        return true;
    }
    if !host.is_empty() && host.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() <= 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && (p.starts_with("0x")
                    || p.starts_with("0X")
                    || p.bytes().all(|b| b.is_ascii_digit()))
        })
    {
        return true;
    }
    false
}

/// Validate URL syntax, scheme, and (if the host is an IP literal) its IP class.
pub fn validate_url_syntax(raw: &str, policy: &SsrfPolicy) -> Result<ParsedUrl, SsrfError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 {
        return Err(SsrfError::InvalidUrl(
            "URL must be between 1 and 512 characters".into(),
        ));
    }
    if trimmed
        .bytes()
        .any(|b| b <= 0x20 || b == 0x7f || b == b'\\' || b == b'#')
    {
        return Err(SsrfError::InvalidUrl(
            "URL contains disallowed characters".into(),
        ));
    }
    let (scheme, rest) = trimmed
        .split_once("://")
        .ok_or_else(|| SsrfError::InvalidUrl("URL must include http:// or https://".into()))?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "https" && scheme != "http" {
        return Err(SsrfError::InvalidUrl(
            "only http:// and https:// URLs are supported".into(),
        ));
    }

    let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return Err(SsrfError::InvalidUrl("missing host".into()));
    }
    if authority.contains('@') {
        return Err(SsrfError::InvalidUrl("URL userinfo is not allowed".into()));
    }

    let (host, port) = if let Some(after_open) = authority.strip_prefix('[') {
        let (v6_str, tail) = after_open
            .split_once(']')
            .ok_or_else(|| SsrfError::InvalidUrl("unclosed IPv6 literal".into()))?;
        let _: Ipv6Addr = v6_str
            .parse()
            .map_err(|_| SsrfError::InvalidUrl("invalid IPv6 address".into()))?;
        let port = if tail.is_empty() {
            if scheme == "https" { 443 } else { 80 }
        } else if let Some(port_str) = tail.strip_prefix(':') {
            port_str
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or_else(|| SsrfError::InvalidUrl("invalid port".into()))?
        } else {
            return Err(SsrfError::InvalidUrl("malformed authority".into()));
        };
        (v6_str.to_ascii_lowercase(), port)
    } else if let Some((h, port_str)) = authority.rsplit_once(':') {
        let port = port_str
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(|| SsrfError::InvalidUrl("invalid port".into()))?;
        (h.trim_end_matches('.').to_ascii_lowercase(), port)
    } else {
        (
            authority.trim_end_matches('.').to_ascii_lowercase(),
            if scheme == "https" { 443 } else { 80 },
        )
    };

    if host.is_empty() || !host.is_ascii() {
        return Err(SsrfError::InvalidUrl("invalid host".into()));
    }
    if looks_like_obfuscated_ipv4(&host) {
        return Err(SsrfError::InvalidUrl(
            "obfuscated numeric IP hosts are not allowed".into(),
        ));
    }

    let allowlisted = policy.is_allowlisted(&host);
    if scheme == "http" && !policy.allow_insecure_urls && !allowlisted {
        return Err(SsrfError::InsecureScheme);
    }
    if let Ok(ip) = host.parse::<IpAddr>()
        && is_blocked_ip(ip)
        && !allowlisted
    {
        return Err(SsrfError::BlockedIp(ip));
    }

    Ok(ParsedUrl {
        scheme,
        host,
        port,
        normalized: trimmed.to_string(),
    })
}

/// Validate URL syntax and resolve DNS, ensuring every returned IP address is permitted.
/// Returns the first validated `SocketAddr` so the caller can pin the connection target.
pub async fn validate_and_resolve(
    raw: &str,
    policy: &SsrfPolicy,
) -> Result<ValidatedTarget, SsrfError> {
    let parsed = validate_url_syntax(raw, policy)?;
    let allowlisted = policy.is_allowlisted(&parsed.host);

    if let Ok(ip) = parsed.host.parse::<IpAddr>() {
        if is_blocked_ip(ip) && !allowlisted {
            return Err(SsrfError::BlockedIp(ip));
        }
        return Ok(ValidatedTarget {
            url: parsed.normalized,
            host: parsed.host,
            port: parsed.port,
            pinned_addr: SocketAddr::new(ip, parsed.port),
            allowlisted,
        });
    }

    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((parsed.host.as_str(), parsed.port))
        .await
        .map_err(|e| SsrfError::Dns(e.to_string()))?
        .collect();
    if addrs.is_empty() {
        return Err(SsrfError::Dns("no addresses returned".into()));
    }
    for addr in &addrs {
        if is_blocked_ip(addr.ip()) && !allowlisted {
            return Err(SsrfError::BlockedIp(addr.ip()));
        }
    }
    Ok(ValidatedTarget {
        url: parsed.normalized,
        host: parsed.host,
        port: parsed.port,
        pinned_addr: addrs[0],
        allowlisted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strict() -> SsrfPolicy {
        SsrfPolicy::default()
    }

    #[test]
    fn blocks_private_loopback_metadata_cgnat_and_ula_ips() {
        let blocked = [
            "0.0.0.0",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.5",
            "192.168.1.10",
            "224.0.0.1",
            "240.0.0.1",
            "::",
            "::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
        ];
        for s in blocked {
            let ip: IpAddr = s.parse().unwrap();
            assert!(is_blocked_ip(ip), "{ip} should be blocked");
        }
        for s in [
            "93.184.216.34",
            "1.1.1.1",
            "2606:2800:220:1:248:1893:25c8:1946",
        ] {
            let ip: IpAddr = s.parse().unwrap();
            assert!(!is_blocked_ip(ip), "{ip} should be allowed");
        }
    }

    #[test]
    fn blocks_insecure_scheme_userinfo_and_obfuscated_ips() {
        assert_eq!(
            validate_url_syntax("http://example.com/hook", &strict()),
            Err(SsrfError::InsecureScheme)
        );
        assert!(validate_url_syntax("https://good.com@169.254.169.254/hook", &strict()).is_err());
        assert!(validate_url_syntax("https://2130706433/hook", &strict()).is_err());
        assert!(validate_url_syntax("https://0x7f000001/hook", &strict()).is_err());
        assert!(
            validate_url_syntax("https://169.254.169.254/latest/meta-data", &strict()).is_err()
        );
        assert!(validate_url_syntax("https://127.0.0.1:9000/hook", &strict()).is_err());
        assert!(validate_url_syntax("https://[fc00::1]/hook", &strict()).is_err());
        assert!(validate_url_syntax("ftp://example.com/hook", &strict()).is_err());
    }

    #[test]
    fn allows_explicit_internal_host_allowlist() {
        let policy = SsrfPolicy {
            allow_internal_hosts: vec!["mock-platform.railway.internal".into(), "127.0.0.1".into()],
            allow_insecure_urls: false,
        };
        assert!(
            validate_url_syntax(
                "http://mock-platform.railway.internal:9000/webhooks/unseen",
                &policy
            )
            .is_ok()
        );
        assert!(validate_url_syntax("http://127.0.0.1:9000/webhooks/unseen", &policy).is_ok());
        // Other internal hosts and arbitrary HTTP remain blocked.
        assert_eq!(
            validate_url_syntax("http://example.com/hook", &policy),
            Err(SsrfError::InsecureScheme)
        );
        assert!(validate_url_syntax("https://169.254.169.254/hook", &policy).is_err());
    }

    #[tokio::test]
    async fn resolve_validates_literal_ips_and_pins_addr() {
        let policy = SsrfPolicy {
            allow_internal_hosts: vec!["127.0.0.1".into()],
            allow_insecure_urls: false,
        };
        let target = validate_and_resolve("http://127.0.0.1:9000/webhooks/unseen", &policy)
            .await
            .unwrap();
        assert_eq!(target.pinned_addr, "127.0.0.1:9000".parse().unwrap());
        assert!(target.allowlisted);

        assert!(matches!(
            validate_and_resolve("https://169.254.169.254/hook", &strict()).await,
            Err(SsrfError::BlockedIp(_))
        ));
    }
}
