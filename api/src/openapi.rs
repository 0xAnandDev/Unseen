//! The OpenAPI 3.1 description of the API, built from the handlers and types themselves.
//!
//! Served at `GET /api/openapi.json`. A copy is kept in `docs/openapi.json`; a test fails
//! when the two differ, so the committed copy can't go stale. To refresh it after
//! changing the API, run (PowerShell):
//!
//! ```text
//! $env:UPDATE_OPENAPI = "1"; cargo test -p unseen-api openapi; Remove-Item Env:UPDATE_OPENAPI
//! ```

use std::sync::LazyLock;

use axum::{
    http::{Method, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use serde_json::json;
use utoipa::{
    Modify, OpenApi, ToSchema,
    openapi::{
        self, ContentBuilder, HeaderBuilder, Ref, RefOr, ResponseBuilder,
        extensions::Extensions,
        schema::{ObjectBuilder, Type},
        security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme},
    },
};
use uuid::Uuid;

use crate::error::{ErrorBody, ErrorCode};
use crate::limits::Tier;
use crate::{
    MAX_BODY_BYTES, auth, cases, complaint, dossier, intake, partners, reports, retention, review,
    reviewer, routes,
};

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Unseen API",
        description = "Stores perceptual fingerprints of intimate images (never the images) so platforms can block re-uploads.\n\n\
Every error answers `{ \"error\": \"...\", \"code\": \"...\" }`: `error` is for people, `code` for programs. New codes may be added.\n\n\
Real cases: open one with `POST /api/cases` (you get a case number and a recovery PIN, once), sign in with them at \
`POST /api/auth/case-session` (a 15-minute token), then use `/api/cases/me/...` with `Authorization: Bearer <token>`. \
The complaint saved there is stored encrypted, and `/api/cases/me/dossier` exports it for filing. `/api/cases/me/reports` keeps the takedown notices the person sent themselves, also encrypted. `DELETE /api/cases/me/details` deletes both at once. \
After 5 wrong PINs in a row a case is locked for 15 minutes (`429 case_locked`), doubling with each further lock up to 24 hours.\n\n\
Reviewers sign in at `POST /api/auth/reviewer-session` and decide cases under `/api/review/...`. Only an approval \
sends a real case's fingerprints to platforms. Case and reviewer tokens are not interchangeable.\n\n\
`/api/*` is rate limited per IP address, in tiers (see `x-rate-limit-tier` on each operation). Every answer carries \
`X-RateLimit-Limit`, `X-RateLimit-Remaining` and `X-RateLimit-Reset` (seconds until the bucket is full); a refused \
request gets `429` with `Retry-After` (seconds). Request bodies are capped at 32 KiB (`413`).\n\n\
Demo only: not connected to real platforms.",
        license(name = "MIT", identifier = "MIT"),
    ),
    paths(
        routes::health,
        routes::submit_hash,
        routes::search_hash,
        routes::withdraw_hash,
        routes::deliveries,
        routes::demo_upload_check,
        intake::create_case,
        auth::case_session,
        intake::my_case,
        intake::case_status,
        intake::submit_case,
        intake::withdraw_case,
        intake::rotate_pin,
        complaint::save_complaint,
        complaint::my_complaint,
        dossier::my_dossier,
        reports::save_reports,
        reports::my_reports,
        retention::delete_my_details,
        reviewer::reviewer_session,
        review::list_cases,
        review::get_case,
        review::decide,
        review::list_audit,
        partners::review_list_partners,
        partners::partner_callback,
        openapi_json,
    ),
    components(schemas(ErrorBody, ErrorCode, cases::CaseStatus)),
    tags(
        (name = "sandbox", description = "The public demo: approved at once, only sent to sandbox platforms, expires after a day"),
        (name = "cases", description = "Real reports: wait for review before any platform hears of them. Sign in with the case number and recovery PIN to get a case session"),
        (name = "review", description = "For reviewers: the queue of real reports, and approving or rejecting them"),
        (name = "partners", description = "Federated partner platforms: signed delivery and outcome callbacks"),
        (name = "service", description = "Health and this document"),
    ),
    modifiers(&Conventions),
)]
pub struct ApiDoc;

/// One entry of a case's webhook history (mirrors `unseen_common::delivery_log::DeliveryLogEntry`).
#[derive(Serialize, ToSchema)]
#[allow(dead_code)]
pub struct DeliveryEntry {
    #[schema(example = "hash.added")]
    event: WebhookEvent,
    stage: DeliveryStage,
    /// Which try this was (0 for `queued`).
    attempt: u32,
    /// Why it failed, for `retrying` and `failed`.
    #[schema(nullable = false)]
    detail: Option<String>,
    /// For `retrying`: how long until the next try.
    #[schema(nullable = false)]
    retry_in_ms: Option<u64>,
    at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize, ToSchema)]
#[allow(dead_code)]
pub enum WebhookEvent {
    #[serde(rename = "hash.added")]
    HashAdded,
    #[serde(rename = "hash.removed")]
    HashRemoved,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
pub enum DeliveryStage {
    Queued,
    Delivered,
    Retrying,
    Failed,
}

/// The mock platform's answer for one fingerprint.
#[derive(Serialize, ToSchema)]
#[allow(dead_code)]
pub struct UploadVerdict {
    /// Would the upload be blocked?
    blocked: bool,
    /// The closest blocked case, if one is within `max_distance`.
    case_id: Option<Uuid>,
    distance: Option<u32>,
    max_distance: i32,
}

/// This document.
#[utoipa::path(
    get,
    path = "/api/openapi.json",
    tag = "service",
    responses((status = 200, description = "The OpenAPI 3.1 description of this API", content_type = "application/json", body = Object)),
)]
pub async fn openapi_json() -> Response {
    (
        [(header::CONTENT_TYPE, "application/json")],
        SPEC_JSON.as_str(),
    )
        .into_response()
}

static SPEC_JSON: LazyLock<String> = LazyLock::new(spec_json);

/// The whole document, as pretty JSON with a final newline (the format of `docs/openapi.json`).
pub fn spec_json() -> String {
    let mut s = ApiDoc::openapi()
        .to_pretty_json()
        .expect("the OpenAPI document serializes");
    s.push('\n');
    s
}

/// Things every operation shares, added here instead of repeating them on each handler:
/// the security schemes, the rate limit tier, and the 413 / 429 answers.
struct Conventions;

impl Modify for Conventions {
    fn modify(&self, doc: &mut openapi::OpenApi) {
        let components = doc.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "secret_key",
            SecurityScheme::ApiKey(ApiKey::Header(ApiKeyValue::with_description(
                "x-secret-key",
                "The sandbox case's secret key, returned once by `POST /api/hashes`",
            ))),
        );
        components.add_security_scheme(
            "case_session",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .description(Some(
                        "A 15-minute case session from `POST /api/auth/case-session`. \
                         Scopes: `case:read`, `case:write`",
                    ))
                    .build(),
            ),
        );
        components.add_security_scheme(
            "reviewer_session",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .description(Some(
                        "A 15-minute reviewer session from `POST /api/auth/reviewer-session`. \
                         Scopes: `review:read`, `review:write`, `review:approve_second`, `review:audit`",
                    ))
                    .build(),
            ),
        );
        let error_json = || {
            ContentBuilder::new()
                .schema(Some(Ref::from_schema_name("ErrorBody")))
                .build()
        };
        let int_header = |description: &str| {
            HeaderBuilder::new()
                .schema(Some(
                    ObjectBuilder::new().schema_type(Type::Integer).build(),
                ))
                .description(Some(description))
                .build()
        };
        components.responses.insert(
            "RateLimited".into(),
            RefOr::T(
                ResponseBuilder::new()
                    .description("Too many requests from this address for this tier (`code`: `rate_limited`)")
                    .content("application/json", error_json())
                    .header("Retry-After", int_header("Seconds until a request will be allowed"))
                    .header("X-RateLimit-Limit", int_header("Requests allowed at once in this tier"))
                    .header("X-RateLimit-Remaining", int_header("Always 0 here"))
                    .header("X-RateLimit-Reset", int_header("Seconds until the bucket is full again"))
                    .build(),
            ),
        );
        components.responses.insert(
            "PayloadTooLarge".into(),
            RefOr::T(
                ResponseBuilder::new()
                    .description(format!(
                        "The body is larger than {} KiB (`code`: `payload_too_large`)",
                        MAX_BODY_BYTES / 1024
                    ))
                    .content("application/json", error_json())
                    .build(),
            ),
        );

        for (path, item) in doc.paths.paths.iter_mut() {
            let ops = [
                (Method::GET, item.get.as_mut()),
                (Method::POST, item.post.as_mut()),
                (Method::PUT, item.put.as_mut()),
                (Method::DELETE, item.delete.as_mut()),
            ];
            for (method, op) in ops {
                let Some(op) = op else { continue };
                if !path.starts_with("/api/") {
                    continue;
                }
                let tier = Tier::for_route(&method, path);
                op.extensions.get_or_insert_with(Default::default).merge(
                    Extensions::builder()
                        .add(
                            "x-rate-limit-tier",
                            json!({
                                "name": tier.name(),
                                "burst": tier.burst(),
                                "replenish_every_ms": tier.replenish_every().as_millis() as u64,
                            }),
                        )
                        .build(),
                );
                // Sign-in documents its own 429 (it can also be `case_locked`).
                op.responses
                    .responses
                    .entry("429".into())
                    .or_insert_with(|| RefOr::Ref(Ref::new("#/components/responses/RateLimited")));
                if op.request_body.is_some() {
                    op.responses.responses.insert(
                        "413".into(),
                        RefOr::Ref(Ref::new("#/components/responses/PayloadTooLarge")),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const SNAPSHOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/openapi.json");

    /// `docs/openapi.json` must match what the code describes. Set `UPDATE_OPENAPI=1`
    /// to rewrite it instead (see the top of this file).
    #[test]
    fn openapi_snapshot_is_up_to_date() {
        let current = spec_json();
        if std::env::var("UPDATE_OPENAPI").is_ok_and(|v| v == "1") {
            std::fs::write(SNAPSHOT, &current).expect("write docs/openapi.json");
            return;
        }
        let committed = std::fs::read_to_string(SNAPSHOT).unwrap_or_default();
        // Git on Windows may check the file out with CRLF line endings.
        assert!(
            committed.replace("\r\n", "\n") == current,
            "docs/openapi.json is out of date. Regenerate it with:\n  \
             $env:UPDATE_OPENAPI = \"1\"; cargo test -p unseen-api openapi; Remove-Item Env:UPDATE_OPENAPI"
        );
    }

    #[test]
    fn it_is_openapi_3_1_and_covers_every_public_route() {
        let doc: Value = serde_json::from_str(&spec_json()).unwrap();
        assert_eq!(doc["openapi"], "3.1.0");
        let routes = [
            ("get", "/health"),
            ("post", "/api/hashes"),
            ("post", "/api/hashes/search"),
            ("delete", "/api/hashes/{case_id}"),
            ("get", "/api/hashes/{case_id}/deliveries"),
            ("post", "/api/demo/upload-check"),
            ("post", "/api/cases"),
            ("post", "/api/auth/case-session"),
            ("get", "/api/cases/me"),
            ("get", "/api/cases/me/status"),
            ("post", "/api/cases/me/submit"),
            ("post", "/api/cases/me/withdraw"),
            ("post", "/api/cases/me/pin"),
            ("put", "/api/cases/me/complaint"),
            ("get", "/api/cases/me/complaint"),
            ("get", "/api/cases/me/dossier"),
            ("put", "/api/cases/me/reports"),
            ("get", "/api/cases/me/reports"),
            ("delete", "/api/cases/me/details"),
            ("post", "/api/auth/reviewer-session"),
            ("get", "/api/review/cases"),
            ("get", "/api/review/cases/{case_number}"),
            ("post", "/api/review/cases/{case_number}/decision"),
            ("get", "/api/review/audit"),
            ("get", "/api/review/partners"),
            ("post", "/api/partners/{slug}/callbacks"),
            ("get", "/api/openapi.json"),
        ];
        let paths = doc["paths"].as_object().unwrap();
        let count: usize = paths.values().map(|p| p.as_object().unwrap().len()).sum();
        assert_eq!(count, routes.len(), "unexpected operations: {paths:#?}");
        for (method, path) in routes {
            let op = &doc["paths"][path][method];
            assert!(op.is_object(), "{method} {path} is missing");
            if path.starts_with("/api/") {
                assert!(
                    op["x-rate-limit-tier"]["name"].is_string(),
                    "{method} {path}"
                );
                assert!(op["responses"]["429"].is_object(), "{method} {path}");
            }
        }
        // The internal endpoint is not part of the public description.
        assert!(doc["paths"]["/internal/active-hashes"].is_null());
        assert_eq!(
            doc["paths"]["/api/cases"]["post"]["x-rate-limit-tier"]["name"],
            "case_open"
        );
        assert_eq!(
            doc["paths"]["/api/cases"]["post"]["responses"]["413"]["$ref"],
            "#/components/responses/PayloadTooLarge"
        );
        // The PIN header routes are gone; the session routes take a bearer token.
        let paths: Vec<&String> = paths.keys().collect();
        assert!(
            !paths
                .iter()
                .any(|p| p.starts_with("/api/cases/") && p.contains("{case_number}")),
            "{paths:?}"
        );
        let auth = &doc["paths"]["/api/auth/case-session"]["post"];
        assert_eq!(auth["x-rate-limit-tier"]["name"], "auth");
        assert_eq!(auth["x-rate-limit-tier"]["burst"], 5);
        assert!(auth["responses"]["401"].is_object());
        assert!(auth["responses"]["429"]["headers"]["Retry-After"].is_object());
        let scheme = &doc["components"]["securitySchemes"]["case_session"];
        assert_eq!(scheme["scheme"], "bearer");
        assert_eq!(scheme["bearerFormat"], "JWT");
        assert!(doc["components"]["securitySchemes"]["recovery_pin"].is_null());
        for (method, path, scope) in [
            ("get", "/api/cases/me", "case:read"),
            ("get", "/api/cases/me/status", "case:read"),
            ("post", "/api/cases/me/submit", "case:write"),
            ("post", "/api/cases/me/withdraw", "case:write"),
            ("post", "/api/cases/me/pin", "case:write"),
            ("put", "/api/cases/me/complaint", "case:write"),
            ("get", "/api/cases/me/complaint", "case:read"),
            ("get", "/api/cases/me/dossier", "case:read"),
            ("put", "/api/cases/me/reports", "case:write"),
            ("get", "/api/cases/me/reports", "case:read"),
            ("delete", "/api/cases/me/details", "case:write"),
        ] {
            let op = &doc["paths"][path][method];
            assert_eq!(
                op["security"][0]["case_session"][0], scope,
                "{method} {path}"
            );
            assert_eq!(
                op["x-rate-limit-tier"]["name"], "case_access",
                "{method} {path}"
            );
            assert!(op["responses"]["401"].is_object(), "{method} {path}");
        }

        let sign_in = &doc["paths"]["/api/auth/reviewer-session"]["post"];
        assert_eq!(sign_in["x-rate-limit-tier"]["name"], "auth");
        assert_eq!(
            doc["components"]["securitySchemes"]["reviewer_session"]["scheme"],
            "bearer"
        );
        for (method, path, scope) in [
            ("get", "/api/review/cases", "review:read"),
            ("get", "/api/review/cases/{case_number}", "review:read"),
            (
                "post",
                "/api/review/cases/{case_number}/decision",
                "review:write",
            ),
            ("get", "/api/review/audit", "review:audit"),
            ("get", "/api/review/partners", "review:audit"),
        ] {
            let op = &doc["paths"][path][method];
            assert_eq!(
                op["security"],
                json!([{ "reviewer_session": [scope] }]),
                "{method} {path}"
            );
            assert_eq!(op["x-rate-limit-tier"]["name"], "standard");
            for status in ["401", "403"] {
                assert!(op["responses"][status].is_object(), "{method} {path}");
            }
        }
    }

    #[test]
    fn delivery_entry_matches_what_the_api_sends() {
        use unseen_common::delivery_log::{DeliveryLogEntry, Stage};
        use unseen_common::job::Event;
        let doc: Value = serde_json::from_str(&spec_json()).unwrap();
        let documented = doc["components"]["schemas"]["DeliveryEntry"]["properties"]
            .as_object()
            .unwrap()
            .clone();
        let sent = DeliveryLogEntry::new(Event::HashAdded, Stage::Retrying, 1)
            .detail("x")
            .retry_in_ms(5);
        let sent = serde_json::to_value(sent).unwrap();
        let mut sent_keys: Vec<_> = sent.as_object().unwrap().keys().cloned().collect();
        let mut doc_keys: Vec<_> = documented.keys().cloned().collect();
        sent_keys.sort();
        doc_keys.sort();
        assert_eq!(sent_keys, doc_keys);
    }

    #[test]
    fn error_codes_are_listed() {
        let doc: Value = serde_json::from_str(&spec_json()).unwrap();
        let codes = doc["components"]["schemas"]["ErrorCode"].to_string();
        for code in [
            "rate_limited",
            "payload_too_large",
            "not_found",
            "invalid_json",
            "unauthorized",
            "mfa_required",
            "invalid_token",
            "insufficient_scope",
            "case_locked",
            "account_locked",
        ] {
            assert!(codes.contains(code), "{code} missing from {codes}");
        }
    }
}
