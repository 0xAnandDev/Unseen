//! Per-IP rate limits, in tiers.
//!
//! Every `/api` route belongs to one tier, chosen by [`Tier::for_route`] from its method
//! and path. Each tier is a token bucket per visitor: up to `burst` requests at once,
//! then one more every `replenish_every`. Tiers count separately, so using up the demo's
//! budget doesn't lock a person out of their case, and the other way round.
//!
//! | Tier          | Routes                                         | Burst | Then         |
//! |---------------|------------------------------------------------|-------|--------------|
//! | `standard`    | sandbox demo, search, deliveries, OpenAPI, `/api/review/…` | 10    | 1 per 0.5 s  |
//! | `case_open`   | `POST /api/cases`                              | 5     | 1 per 60 s   |
//! | `case_access` | `/api/cases/me/…` (case session)               | 10    | 1 per 6 s    |
//! | `auth`        | `POST /api/auth/…` (case and reviewer sign-in) | 5     | 1 per 12 s   |
//!
//! Every answer carries `X-RateLimit-Limit` (the burst), `X-RateLimit-Remaining` and
//! `X-RateLimit-Reset` (seconds until the bucket is full again). A refused request gets
//! `429`, `Retry-After` (seconds) and `{ "error": "...", "code": "rate_limited" }`.
//!
//! IPv6 visitors are counted per /64 network, since one home or phone usually gets a
//! whole /64 and could otherwise get a fresh budget from every address in it.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    extract::{MatchedPath, Request, State},
    http::{HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::Response,
};
use governor::{
    Quota, RateLimiter,
    clock::{Clock, DefaultClock},
    middleware::StateInformationMiddleware,
    state::keyed::DefaultKeyedStateStore,
};

use crate::client_ip;
use crate::error::{ErrorCode, error_response};

pub const X_RATELIMIT_LIMIT: HeaderName = HeaderName::from_static("x-ratelimit-limit");
pub const X_RATELIMIT_REMAINING: HeaderName = HeaderName::from_static("x-ratelimit-remaining");
pub const X_RATELIMIT_RESET: HeaderName = HeaderName::from_static("x-ratelimit-reset");

/// The headers browsers must be allowed to read (CORS `expose_headers`).
pub const EXPOSED_HEADERS: [HeaderName; 4] = [
    header::RETRY_AFTER,
    X_RATELIMIT_LIMIT,
    X_RATELIMIT_REMAINING,
    X_RATELIMIT_RESET,
];

/// A rate limit tier. See the table at the top of this file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Standard,
    CaseOpen,
    CaseAccess,
    Auth,
}

impl Tier {
    pub const ALL: [Tier; 4] = [Tier::Standard, Tier::CaseOpen, Tier::CaseAccess, Tier::Auth];

    /// The name used in docs and in the OpenAPI `x-rate-limit-tier` field.
    pub fn name(self) -> &'static str {
        match self {
            Tier::Standard => "standard",
            Tier::CaseOpen => "case_open",
            Tier::CaseAccess => "case_access",
            Tier::Auth => "auth",
        }
    }

    /// Requests allowed at once.
    pub fn burst(self) -> u32 {
        match self {
            Tier::Standard => 10,
            Tier::CaseOpen => 5,
            Tier::CaseAccess => 10,
            Tier::Auth => 5,
        }
    }

    /// How often one more request is allowed after the burst is used up.
    pub fn replenish_every(self) -> Duration {
        match self {
            Tier::Standard => Duration::from_millis(500),
            Tier::CaseOpen => Duration::from_secs(60),
            Tier::CaseAccess => Duration::from_secs(6),
            // 5 per minute.
            Tier::Auth => Duration::from_secs(12),
        }
    }

    /// The tier of a route, from its method and path template as written in the router
    /// (e.g. `/api/cases/me/status`). The OpenAPI document uses this too.
    pub fn for_route(method: &Method, path: &str) -> Tier {
        if path == "/api/cases" && method == Method::POST {
            Tier::CaseOpen
        } else if path.starts_with("/api/auth/") {
            Tier::Auth
        } else if path.starts_with("/api/cases/") {
            Tier::CaseAccess
        } else {
            Tier::Standard
        }
    }

    fn quota(self) -> Quota {
        Quota::with_period(self.replenish_every())
            .expect("replenish period is not zero")
            .allow_burst(NonZeroU32::new(self.burst()).expect("burst is not zero"))
    }

    fn index(self) -> usize {
        match self {
            Tier::Standard => 0,
            Tier::CaseOpen => 1,
            Tier::CaseAccess => 2,
            Tier::Auth => 3,
        }
    }
}

type Limiter =
    RateLimiter<IpAddr, DefaultKeyedStateStore<IpAddr>, DefaultClock, StateInformationMiddleware>;

/// One limiter per tier, shared by every request. Cheap to clone.
#[derive(Clone)]
pub struct RateLimits {
    limiters: Arc<[Limiter; 4]>,
    behind_proxy: bool,
}

impl RateLimits {
    /// `behind_proxy`: read the visitor's IP from `X-Forwarded-For` (see `TRUST_PROXY`).
    pub fn new(behind_proxy: bool) -> Self {
        let make = |tier: Tier| RateLimiter::keyed(tier.quota()).with_middleware();
        RateLimits {
            limiters: Arc::new(Tier::ALL.map(make)),
            behind_proxy,
        }
    }

    /// Forget visitors whose buckets are full again, so memory doesn't grow forever.
    pub fn forget_idle(&self) {
        for limiter in self.limiters.iter() {
            limiter.retain_recent();
            limiter.shrink_to_fit();
        }
    }

    /// Count one request from `ip` against `tier`.
    pub fn check(&self, tier: Tier, ip: IpAddr) -> Decision {
        let limiter = &self.limiters[tier.index()];
        let period = tier.replenish_every();
        let burst = tier.burst();
        match limiter.check_key(&bucket_key(ip)) {
            Ok(snapshot) => {
                let remaining = snapshot.remaining_burst_capacity();
                Decision {
                    allowed: true,
                    limit: burst,
                    remaining,
                    reset: period * (burst - remaining),
                    retry_after: Duration::ZERO,
                }
            }
            Err(not_until) => {
                let wait = not_until.wait_time_from(limiter.clock().now());
                Decision {
                    allowed: false,
                    limit: burst,
                    remaining: 0,
                    reset: wait + period * (burst - 1),
                    retry_after: wait,
                }
            }
        }
    }
}

/// The outcome of [`RateLimits::check`].
#[derive(Debug, Clone, Copy)]
pub struct Decision {
    pub allowed: bool,
    pub limit: u32,
    pub remaining: u32,
    /// Until the bucket is completely full again.
    pub reset: Duration,
    /// Until the next request is allowed (zero when allowed).
    pub retry_after: Duration,
}

impl Decision {
    fn set_headers(&self, res: &mut Response) {
        let headers = res.headers_mut();
        headers.insert(X_RATELIMIT_LIMIT, self.limit.into());
        headers.insert(X_RATELIMIT_REMAINING, self.remaining.into());
        headers.insert(X_RATELIMIT_RESET, whole_seconds(self.reset).into());
        if !self.allowed {
            headers.insert(
                header::RETRY_AFTER,
                HeaderValue::from(whole_seconds(self.retry_after).max(1)),
            );
        }
    }
}

/// Middleware: count the request against its route's tier, refuse it with 429 when the
/// bucket is empty, and add the rate limit headers to every answer.
/// Add it with `route_layer`, so the matched route is known.
pub async fn enforce(State(limits): State<RateLimits>, req: Request, next: Next) -> Response {
    let tier = req
        .extensions()
        .get::<MatchedPath>()
        .map(|p| Tier::for_route(req.method(), p.as_str()))
        .unwrap_or(Tier::Standard);
    // A request whose address is unknown (only possible in tests) shares one bucket.
    let ip = client_ip::resolve(req.headers(), req.extensions(), limits.behind_proxy)
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let decision = limits.check(tier, ip);
    let mut res = if decision.allowed {
        next.run(req).await
    } else {
        let wait = whole_seconds(decision.retry_after).max(1);
        error_response(
            StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::RateLimited,
            format!(
                "too many requests, try again in {wait} second{}",
                if wait == 1 { "" } else { "s" }
            ),
        )
    };
    decision.set_headers(&mut res);
    res
}

/// IPv4 as is; IPv6 cut to its /64 network.
fn bucket_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let s = v6.segments();
                IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        },
    }
}

/// Rounded up, so a client that waits this long is never refused for being early.
fn whole_seconds(d: Duration) -> u64 {
    d.as_secs() + u64::from(d.subsec_nanos() > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, body::Body, extract::ConnectInfo, middleware, routing::get, routing::post};
    use std::net::SocketAddr;
    use tower::ServiceExt;

    fn router(limits: RateLimits) -> Router {
        Router::new()
            .route("/api/hashes/search", post(|| async { "ok" }))
            .route("/api/cases", post(|| async { "ok" }))
            .route("/api/cases/me/status", get(|| async { "ok" }))
            .route("/api/auth/case-session", post(|| async { "ok" }))
            .route_layer(middleware::from_fn_with_state(limits, enforce))
    }

    fn req(method: Method, path: &str, ip: [u8; 4]) -> Request {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::empty())
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from((ip, 1234))));
        req
    }

    #[test]
    fn routes_get_the_right_tier() {
        use Tier::*;
        let cases = [
            (Method::POST, "/api/cases", CaseOpen),
            (Method::POST, "/api/auth/case-session", Auth),
            (Method::POST, "/api/auth/reviewer-session", Auth),
            (Method::GET, "/api/review/cases", Standard),
            (Method::GET, "/api/review/cases/{case_number}", Standard),
            (
                Method::POST,
                "/api/review/cases/{case_number}/decision",
                Standard,
            ),
            (Method::GET, "/api/review/audit", Standard),
            (Method::GET, "/api/review/partners", Standard),
            (Method::POST, "/api/partners/{slug}/callbacks", Standard),
            (Method::GET, "/api/cases/me", CaseAccess),
            (Method::GET, "/api/cases/me/status", CaseAccess),
            (Method::POST, "/api/cases/me/submit", CaseAccess),
            (Method::POST, "/api/cases/me/withdraw", CaseAccess),
            (Method::POST, "/api/cases/me/pin", CaseAccess),
            (Method::PUT, "/api/cases/me/complaint", CaseAccess),
            (Method::PUT, "/api/cases/me/reports", CaseAccess),
            (Method::DELETE, "/api/cases/me/details", CaseAccess),
            (Method::GET, "/api/cases/me/dossier", CaseAccess),
            (Method::POST, "/api/hashes", Standard),
            (Method::POST, "/api/hashes/search", Standard),
            (Method::DELETE, "/api/hashes/{case_id}", Standard),
            (Method::GET, "/api/hashes/{case_id}/deliveries", Standard),
            (Method::POST, "/api/demo/upload-check", Standard),
            (Method::GET, "/api/openapi.json", Standard),
        ];
        for (method, path, tier) in cases {
            assert_eq!(Tier::for_route(&method, path), tier, "{method} {path}");
        }
    }

    #[test]
    fn ipv6_neighbours_share_a_bucket() {
        let a: IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:2:bbbb::2".parse().unwrap();
        let other: IpAddr = "2001:db8:1:3::1".parse().unwrap();
        assert_eq!(bucket_key(a), bucket_key(b));
        assert_ne!(bucket_key(a), bucket_key(other));
        let mapped: IpAddr = "::ffff:203.0.113.7".parse().unwrap();
        assert_eq!(bucket_key(mapped), "203.0.113.7".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn seconds_round_up() {
        assert_eq!(whole_seconds(Duration::ZERO), 0);
        assert_eq!(whole_seconds(Duration::from_millis(1)), 1);
        assert_eq!(whole_seconds(Duration::from_millis(1000)), 1);
        assert_eq!(whole_seconds(Duration::from_millis(59_001)), 60);
    }

    #[tokio::test]
    async fn every_answer_has_rate_limit_headers() {
        let app = router(RateLimits::new(false));
        let res = app
            .oneshot(req(Method::POST, "/api/hashes/search", [192, 0, 2, 1]))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let h = res.headers();
        assert_eq!(h[&X_RATELIMIT_LIMIT], "10");
        assert_eq!(h[&X_RATELIMIT_REMAINING], "9");
        assert_eq!(h[&X_RATELIMIT_RESET], "1"); // one token back after 0.5 s, rounded up
        assert!(h.get(header::RETRY_AFTER).is_none());
    }

    #[tokio::test]
    async fn an_empty_bucket_gets_429_with_retry_after_and_a_code() {
        let app = router(RateLimits::new(false));
        let ip = [192, 0, 2, 2];
        for i in 0..Tier::CaseOpen.burst() {
            let res = app
                .clone()
                .oneshot(req(Method::POST, "/api/cases", ip))
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK, "request {i}");
        }
        let res = app
            .clone()
            .oneshot(req(Method::POST, "/api/cases", ip))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
        let h = res.headers().clone();
        assert_eq!(h[&X_RATELIMIT_LIMIT], "5");
        assert_eq!(h[&X_RATELIMIT_REMAINING], "0");
        let retry: u64 = h[header::RETRY_AFTER].to_str().unwrap().parse().unwrap();
        assert!((59..=60).contains(&retry), "Retry-After {retry}");
        let reset: u64 = h[&X_RATELIMIT_RESET].to_str().unwrap().parse().unwrap();
        assert!(reset >= 4 * 60 + 59, "X-RateLimit-Reset {reset}");
        let body = http_body_util::BodyExt::collect(res.into_body())
            .await
            .unwrap()
            .to_bytes();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["code"], "rate_limited");
        assert!(body["error"].as_str().unwrap().contains("try again"));
    }

    #[tokio::test]
    async fn sign_in_allows_5_a_minute() {
        let app = router(RateLimits::new(false));
        let ip = [192, 0, 2, 5];
        for i in 0..5 {
            let res = app
                .clone()
                .oneshot(req(Method::POST, "/api/auth/case-session", ip))
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK, "request {i}");
        }
        let res = app
            .clone()
            .oneshot(req(Method::POST, "/api/auth/case-session", ip))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(res.headers()[&X_RATELIMIT_LIMIT], "5");
        let retry: u64 = res.headers()[header::RETRY_AFTER]
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!((11..=12).contains(&retry), "Retry-After {retry}");
        // Using up sign-in leaves the session routes alone.
        let res = app
            .oneshot(req(Method::GET, "/api/cases/me/status", ip))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn tiers_and_visitors_count_separately() {
        let app = router(RateLimits::new(false));
        let ip = [192, 0, 2, 3];
        for _ in 0..=Tier::CaseOpen.burst() {
            app.clone()
                .oneshot(req(Method::POST, "/api/cases", ip))
                .await
                .unwrap();
        }
        // case_open is used up for this visitor...
        let res = app
            .clone()
            .oneshot(req(Method::POST, "/api/cases", ip))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
        // ...but their other tiers are untouched...
        for path in ["/api/cases/me/status"] {
            let res = app
                .clone()
                .oneshot(req(Method::GET, path, ip))
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(res.headers()[&X_RATELIMIT_LIMIT], "10");
        }
        let res = app
            .clone()
            .oneshot(req(Method::POST, "/api/hashes/search", ip))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        // ...and another visitor still has a full case_open bucket.
        let res = app
            .oneshot(req(Method::POST, "/api/cases", [192, 0, 2, 4]))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[&X_RATELIMIT_REMAINING], "4");
    }
}
