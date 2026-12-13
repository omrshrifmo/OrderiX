use axum::Router;
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{any, get, post};
use serde_json::json;

use crate::security::AuthenticatedUser;
use crate::server::AppState;

pub fn build_parity_router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/license/renewal-banner",
            get(license_renewal_banner_handler),
        )
        .route("/api/license/revoke", post(license_revoke_handler))
        .route(
            "/api/printers/print-bill",
            any(crate::print_routes::print_bill_handler),
        )
        .route(
            "/api/printers/print-kot",
            any(crate::print_routes::print_kot_handler),
        )
        .merge(crate::routes_finance::router())
        .merge(crate::routes_hr::router())
        .merge(crate::routes_integrations::router())
}

async fn license_renewal_banner_handler(State(st): State<AppState>) -> impl IntoResponse {
    match st.db.read(|conn| {
        let row: Option<(Option<String>, Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT status, plan, expires_at FROM license_state ORDER BY rowid DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok();
        let (status, plan, expires_at) = row.unwrap_or((None, None, None));
        let show_banner = matches!(
            status.as_deref(),
            Some("expiring_soon" | "expired" | "grace")
        );
        Ok(json!({
            "show": show_banner,
            "status": status.unwrap_or_else(|| "active".to_string()),
            "plan": plan,
            "expires_at": expires_at,
        }))
    }) {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

pub(crate) async fn proxy_to_api_worker_with_options(
    req: axum::extract::Request,
    override_path: Option<&str>,
    override_port: Option<u16>,
) -> axum::response::Response {
    use std::sync::OnceLock;
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    let Some(client) = CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(30))
                .no_proxy()
                .build()
                .ok()
        })
        .as_ref()
    else {
        return axum::response::Response::builder()
            .status(axum::http::StatusCode::BAD_GATEWAY)
            .body(axum::body::Body::from("proxy client unavailable"))
            .unwrap_or_default();
    };

    let port = match override_port {
        Some(p) => p.to_string(),
        None => match std::env::var("ORDERIX_INTERNAL_API_PORT") {
            Ok(p) if !p.trim().is_empty() => p,
            _ => {
                let path = override_path.unwrap_or_else(|| req.uri().path());
                // Per-path degradation decision (6.3.0): PWA shell assets
                // (manifest/sw.js) stay servable offline; everything else
                // gets an honest 503 instead of a fake-200 placeholder page.
                if path.ends_with("manifest.json") || path.ends_with("sw.js") {
                    let body = if path.ends_with("manifest.json") {
                        r#"{"name":"OrderiX Customer","short_name":"OrderiX","start_url":"/customer","display":"standalone"}"#
                    } else {
                        "self.addEventListener('fetch',function(){});"
                    };
                    return axum::response::Response::builder()
                        .status(StatusCode::OK)
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(body))
                        .unwrap_or_default();
                }
                return axum::response::Response::builder()
                    .status(StatusCode::SERVICE_UNAVAILABLE)
                    .header("content-type", "application/json")
                    .body(axum::body::Body::from(
                        r#"{"error":"customer API worker unavailable","code":"WORKER_UNAVAILABLE"}"#,
                    ))
                    .unwrap_or_default();
            }
        },
    };
    let path_and_query = match override_path {
        Some(p) => match req.uri().query() {
            Some(q) => format!("{p}?{q}"),
            None => p.to_string(),
        },
        None => req
            .uri()
            .path_and_query()
            .map(|pq| pq.as_str())
            .unwrap_or("/")
            .to_string(),
    };
    let target_url = format!("http://127.0.0.1:{port}{path_and_query}");

    let method = reqwest::Method::from_bytes(req.method().as_str().as_bytes())
        .unwrap_or(reqwest::Method::GET);
    let mut builder = client.request(method, &target_url);

    for (name, value) in req.headers() {
        let n = name.as_str();
        if n.eq_ignore_ascii_case("host")
            || n.eq_ignore_ascii_case("connection")
            || n.eq_ignore_ascii_case("content-length")
            || n.eq_ignore_ascii_case("transfer-encoding")
        {
            continue;
        }
        if let Ok(val) = value.to_str() {
            builder = builder.header(n, val);
        }
    }

    let body_bytes = match axum::body::to_bytes(req.into_body(), 32 * 1024 * 1024).await {
        Ok(b) => b,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("failed reading request body: {e}") })),
            )
                .into_response();
        }
    };
    if !body_bytes.is_empty() {
        builder = builder.body(body_bytes);
    }

    match builder.send().await {
        Ok(resp) => {
            let status =
                StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let mut out_headers = axum::http::HeaderMap::new();
            for (name, value) in resp.headers() {
                let n = name.as_str();
                if n.eq_ignore_ascii_case("transfer-encoding")
                    || n.eq_ignore_ascii_case("connection")
                {
                    continue;
                }
                if let (Ok(hn), Ok(hv)) = (
                    axum::http::HeaderName::from_bytes(name.as_str().as_bytes()),
                    axum::http::HeaderValue::from_bytes(value.as_bytes()),
                ) {
                    out_headers.insert(hn, hv);
                }
            }
            let bytes = resp.bytes().await.unwrap_or_default();
            (status, out_headers, bytes).into_response()
        }
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": format!("api-worker upstream unavailable: {e}") })),
        )
            .into_response(),
    }
}

async fn license_revoke_handler(
    State(st): State<AppState>,
    Extension(user): Extension<AuthenticatedUser>,
) -> impl IntoResponse {
    if !matches!(
        user.role.trim().to_ascii_lowercase().as_str(),
        "owner" | "admin"
    ) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "Owner role required to revoke license" })),
        )
            .into_response();
    }
    match st
        .db
        .write(|conn| {
            let deleted = conn.execute("DELETE FROM _flo_hardware_license WHERE id = 1", [])?;
            Ok(json!({ "ok": true, "revoked": deleted > 0 }))
        })
        .await
    {
        Ok(v) => (StatusCode::OK, Json(v)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}
