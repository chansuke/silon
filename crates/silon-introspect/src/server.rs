//! Local HTTP API over an [`IntrospectionRegistry`].
//!
//! - `GET /features` lists registered features with their action schemas.
//! - `GET /state/{name}` returns a feature's state.
//! - `POST /dispatch/{name}` dispatches the JSON body as an action and returns
//!   the updated state.
//! - `GET /history/{name}` returns the actions recorded since attach.
//! - `GET /replay/{name}[?through=SEQ]` replays them without changing the store.

use std::net::{SocketAddr, TcpListener};
use std::thread::JoinHandle;

use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{IntrospectionRegistry, StoreHandle};

/// Loopback address the server binds to unless told otherwise.
pub const DEFAULT_ADDR: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 3737);

pub fn router(registry: IntrospectionRegistry) -> Router {
    Router::new()
        .route("/features", get(list_features))
        .route("/state/{name}", get(get_state))
        .route("/dispatch/{name}", post(dispatch))
        .route("/history/{name}", get(get_history))
        .route("/replay/{name}", get(replay))
        .with_state(registry)
}

/// Names another address to serve on than [`DEFAULT_ADDR`], to run several
/// apps at once.
pub const ADDR_VAR: &str = "SILON_INTROSPECT_ADDR";

/// Serves `registry` on the address in [`ADDR_VAR`], or else on
/// [`DEFAULT_ADDR`], and reports how that went on stderr. An app that cannot
/// be inspected still runs.
pub fn serve(registry: IntrospectionRegistry) {
    let value = std::env::var(ADDR_VAR).ok();
    let served = parse_addr(value.as_deref()).and_then(|addr| {
        spawn_server(registry, addr).map_err(|err| format!("cannot serve on {addr}: {err}"))?;
        Ok(addr)
    });
    match served {
        Ok(addr) => eprintln!("introspection server listening on http://{addr}"),
        Err(err) => eprintln!("introspection server failed to start: {err}"),
    }
}

/// Only loopback addresses: whoever reaches the server controls the app.
fn parse_addr(value: Option<&str>) -> Result<SocketAddr, String> {
    let Some(value) = value else {
        return Ok(DEFAULT_ADDR);
    };
    let addr: SocketAddr = value
        .parse()
        .map_err(|err| format!("{ADDR_VAR} is `{value}`: {err}"))?;
    if addr.ip().is_loopback() {
        Ok(addr)
    } else {
        Err(format!("{ADDR_VAR} is `{value}`: not a loopback address"))
    }
}

/// Binds `addr` now, so that errors such as a taken port surface to the
/// caller, then serves on a dedicated thread with its own Tokio runtime.
pub fn spawn_server(
    registry: IntrospectionRegistry,
    addr: SocketAddr,
) -> std::io::Result<JoinHandle<()>> {
    let listener = TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("silon-introspect")
        .enable_io()
        .build()?;

    std::thread::Builder::new()
        .name("silon-introspect".into())
        .spawn(move || {
            runtime.block_on(async move {
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(listener) => listener,
                    Err(err) => return eprintln!("silon-introspect: {err}"),
                };
                if let Err(err) = axum::serve(listener, router(registry)).await {
                    eprintln!("silon-introspect: server stopped: {err}");
                }
            });
        })
}

async fn list_features(
    State(registry): State<IntrospectionRegistry>,
) -> Result<Json<Value>, ApiError> {
    let mut features = Vec::new();
    for handle in registry.handles() {
        let schema = handle.get_schema().await.map_err(ApiError::unavailable)?;
        features.push(json!({ "name": handle.name(), "schema": schema }));
    }
    Ok(Json(Value::Array(features)))
}

async fn get_state(
    State(registry): State<IntrospectionRegistry>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let state = find(&registry, &name)?
        .get_state()
        .await
        .map_err(ApiError::unavailable)?;
    Ok(Json(state))
}

async fn dispatch(
    State(registry): State<IntrospectionRegistry>,
    Path(name): Path<String>,
    Json(action): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let state = find(&registry, &name)?
        .dispatch_json(action)
        .await
        .map_err(ApiError::bad_request)?;
    Ok(Json(state))
}

async fn get_history(
    State(registry): State<IntrospectionRegistry>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let history = find(&registry, &name)?
        .get_history()
        .await
        .map_err(ApiError::unavailable)?;
    Ok(Json(history))
}

#[derive(Deserialize)]
struct ReplayQuery {
    through: Option<u64>,
}

async fn replay(
    State(registry): State<IntrospectionRegistry>,
    Path(name): Path<String>,
    query: Result<Query<ReplayQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let Query(query) = query.map_err(|rejection| ApiError::bad_request(rejection.body_text()))?;
    let replayed = find(&registry, &name)?
        .replay(query.through)
        .await
        .map_err(ApiError::bad_request)?;
    Ok(Json(replayed))
}

fn find(registry: &IntrospectionRegistry, name: &str) -> Result<StoreHandle, ApiError> {
    registry.get(name).ok_or_else(|| ApiError {
        status: StatusCode::NOT_FOUND,
        message: format!("unknown feature `{name}`"),
    })
}

/// An error answered as `{"error": message}` with `status`.
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn unavailable(message: String) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message,
        }
    }

    fn bad_request(message: String) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::fake_store;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use tower::ServiceExt;

    fn registry() -> IntrospectionRegistry {
        let registry = IntrospectionRegistry::default();
        registry.register(fake_store("counter"));
        registry
    }

    async fn call(router: Router, request: Request<Body>) -> (StatusCode, Value) {
        let response = router.oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    fn get(uri: &str) -> Request<Body> {
        Request::get(uri).body(Body::empty()).unwrap()
    }

    fn post(uri: &str, body: &str) -> Request<Body> {
        Request::post(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_owned()))
            .unwrap()
    }

    #[test]
    fn only_loopback_addresses_are_served() {
        let local = |text: &str| Ok(text.parse().unwrap());
        assert_eq!(parse_addr(None), Ok(DEFAULT_ADDR));
        assert_eq!(parse_addr(Some("127.0.0.1:3738")), local("127.0.0.1:3738"));
        assert_eq!(parse_addr(Some("[::1]:80")), local("[::1]:80"));

        let error = |value| parse_addr(Some(value)).unwrap_err();
        assert!(error("0.0.0.0:3737").ends_with("not a loopback address"));
        assert!(error("192.168.0.2:3737").ends_with("not a loopback address"));
        assert!(error("3737").starts_with("SILON_INTROSPECT_ADDR is `3737`: "));
    }

    #[tokio::test]
    async fn features_lists_names_and_schemas() {
        let (status, body) = call(router(registry()), get("/features")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!([{ "name": "counter", "schema": { "enum": ["Increment"] } }])
        );
    }

    #[tokio::test]
    async fn state_and_dispatch_reach_the_store() {
        let app = router(registry());

        let (status, body) = call(app.clone(), get("/state/counter")).await;
        assert_eq!((status, body), (StatusCode::OK, json!({ "count": 0 })));

        let (status, body) = call(app.clone(), post("/dispatch/counter", r#""Increment""#)).await;
        assert_eq!((status, body), (StatusCode::OK, json!({ "count": 1 })));

        let (_, body) = call(app, get("/state/counter")).await;
        assert_eq!(body, json!({ "count": 1 }));
    }

    #[tokio::test]
    async fn rejected_action_is_a_bad_request() {
        let (status, body) = call(router(registry()), post("/dispatch/counter", r#""Nope""#)).await;

        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body, json!({ "error": r#"unknown action: "Nope""# }));
    }

    #[tokio::test]
    async fn history_and_replay_reach_the_store() {
        let app = router(registry());
        call(app.clone(), post("/dispatch/counter", r#""Increment""#)).await;
        call(app.clone(), post("/dispatch/counter", r#""Increment""#)).await;

        let (status, body) = call(app.clone(), get("/history/counter")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["entries"][1],
            json!({ "seq": 1, "action": "Increment" })
        );

        let (status, body) = call(app.clone(), get("/replay/counter")).await;
        assert_eq!(
            (status, body),
            (
                StatusCode::OK,
                json!({ "state": { "count": 2 }, "through": null, "matches_current": true })
            )
        );

        let (status, body) = call(app.clone(), get("/replay/counter?through=0")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["state"], json!({ "count": 1 }));
        assert_eq!(body["matches_current"], json!(false));

        let (status, body) = call(app.clone(), get("/replay/counter?through=5")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body, json!({ "error": "entry 5 has not been recorded" }));

        let (status, body) = call(app, get("/replay/counter?through=minus")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            body["error"].as_str().unwrap().contains("through"),
            "{body}"
        );
    }

    #[tokio::test]
    async fn unknown_feature_is_not_found() {
        let app = router(registry());

        let (status, body) = call(app.clone(), get("/state/missing")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body, json!({ "error": "unknown feature `missing`" }));

        let (status, _) = call(app.clone(), post("/dispatch/missing", r#""Increment""#)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _) = call(app.clone(), get("/history/missing")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _) = call(app, get("/replay/missing")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
