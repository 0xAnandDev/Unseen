//! The visitor's IP address, for the audit log (as an HMAC, never stored raw).

use std::net::{IpAddr, SocketAddr};

use axum::{
    extract::{ConnectInfo, FromRequestParts},
    http::{Extensions, HeaderMap, request::Parts},
};

use crate::AppState;
use crate::audit::{self, Actor};

/// The visitor's IP, if known. Never fails: a request without one is still served.
///
/// Behind a hosting proxy (`TRUST_PROXY=true`) it is the first address in
/// `X-Forwarded-For` (or `X-Real-IP`), as for rate limiting; otherwise the address
/// that connected. When not behind a proxy those headers are ignored, since anyone
/// could send them.
#[derive(Debug, Clone, Copy)]
pub struct ClientIp(pub Option<IpAddr>);

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Ok(ClientIp(resolve(
            &parts.headers,
            &parts.extensions,
            state.web.behind_proxy,
        )))
    }
}

/// Where a request came from. Shared by the audit log and the rate limiter, so both
/// agree on who the visitor is.
pub fn resolve(headers: &HeaderMap, extensions: &Extensions, behind_proxy: bool) -> Option<IpAddr> {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .and_then(|v| v.trim().parse::<IpAddr>().ok())
    };
    let connected = extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip());
    if behind_proxy {
        header("x-forwarded-for")
            .or_else(|| header("x-real-ip"))
            .or(connected)
    } else {
        connected
    }
}

impl ClientIp {
    /// The audit actor for a victim making this request.
    pub fn victim(&self, state: &AppState) -> Actor {
        Actor::victim(self.hmac(state))
    }

    /// The audit actor for a signed-in reviewer making this request.
    pub fn reviewer(&self, state: &AppState, reviewer_id: &str) -> Actor {
        Actor::reviewer(reviewer_id, self.hmac(state))
    }

    /// HMAC of the IP with `AUDIT_IP_KEY`; `None` without a key or an IP.
    pub fn hmac(&self, state: &AppState) -> Option<String> {
        let key = state.cases.audit_ip_key.as_deref()?;
        Some(audit::ip_hmac(key, self.0?))
    }
}
