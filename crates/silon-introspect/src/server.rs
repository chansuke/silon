//! Local HTTP API over an [`IntrospectionRegistry`].
//!
//! - `GET /features` lists registered features with their action schemas.
//! - `GET /state/{name}` returns a feature's state.
//! - `POST /dispatch/{name}` dispatches the JSON body as an action and returns
//!   the updated state.
//! - `GET /history/{name}[?after=REVISION]` returns the actions recorded since
//!   attach. With `after`, it answers once the history has another revision,
//!   or with what there is after [`HISTORY_WAIT`].
//! - `GET /replay/{name}[?through=SEQ]` replays them without changing the store.
//! - `GET /crash/{name}` returns what the store left when `update` or an effect panicked in
//!   the last run, or `null`.
//!
//! Only requests for a loopback host are answered, and a browser page may
//! call only from a loopback origin. Otherwise a site whose name resolves to
//! 127.0.0.1 could drive the app from a browser (DNS rebinding).
//!
//! A store whose main thread does not answer within [`ANSWER_WAIT`] gets
//! `503 Service Unavailable`. A wait for a change checks that every
//! [`CHECK_EVERY`], so it ends soon after the store gets stuck.

use std::net::{SocketAddr, TcpListener};
use std::thread::JoinHandle;
use std::time::Duration;

use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, Request, State};
use axum::http::uri::Authority;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::{IntrospectionRegistry, StoreHandle};

/// Loopback address the server binds to unless told otherwise.
pub const DEFAULT_ADDR: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 3737);

/// How long a request for a changed history waits for a change.
pub const HISTORY_WAIT: Duration = Duration::from_secs(10);
/// How often a wait for a change checks that the store still answers.
pub const CHECK_EVERY: Duration = Duration::from_secs(1);
/// How long the main thread of a store has to answer.
pub const ANSWER_WAIT: Duration = Duration::from_secs(3);

pub fn router(registry: IntrospectionRegistry) -> Router {
    Router::new()
        .route("/features", get(list_features))
        .route("/state/{name}", get(get_state))
        .route("/dispatch/{name}", post(dispatch))
        .route("/history/{name}", get(get_history))
        .route("/replay/{name}", get(replay))
        .route("/crash/{name}", get(get_crash))
        .with_state(registry)
        .layer(middleware::from_fn(only_local))
}

/// Refuses a request for another host than a loopback one, or from a
/// browser page that is not on one.
async fn only_local(request: Request, next: Next) -> Response {
    match local_caller(request.headers()) {
        Ok(()) => next.run(request).await,
        Err(message) => ApiError {
            status: StatusCode::FORBIDDEN,
            message,
        }
        .into_response(),
    }
}

fn local_caller(headers: &HeaderMap) -> Result<(), String> {
    let text = |name| headers.get(name).map(|value| value.to_str().unwrap_or(""));
    let host = text(header::HOST).unwrap_or("");
    let host_is_local = host
        .parse::<Authority>()
        .is_ok_and(|authority| is_loopback(authority.host()));
    if !host_is_local {
        return Err(format!("host `{host}` is not a loopback address"));
    }
    // Browsers send an origin with cross-site requests and every POST.
    if let Some(origin) = text(header::ORIGIN) {
        let origin_is_local = origin
            .parse::<Uri>()
            .ok()
            .and_then(|uri| uri.host().map(is_loopback))
            .unwrap_or(false);
        if !origin_is_local {
            return Err(format!("origin `{origin}` is not a loopback address"));
        }
    }
    Ok(())
}

/// `localhost` or a loopback IP, as a URL writes it (IPv6 in brackets).
fn is_loopback(host: &str) -> bool {
    let ip = host.strip_prefix('[').and_then(|ip| ip.strip_suffix(']'));
    host.eq_ignore_ascii_case("localhost")
        || ip
            .unwrap_or(host)
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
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
    serve_on(TcpListener::bind(addr)?, registry)
}

fn serve_on(
    listener: TcpListener,
    registry: IntrospectionRegistry,
) -> std::io::Result<JoinHandle<()>> {
    listener.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("silon-introspect")
        .enable_all()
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
        let schema = answered(&handle, handle.get_schema()).await?;
        let schema = schema.map_err(ApiError::unavailable)?;
        features.push(json!({ "name": handle.name(), "schema": schema }));
    }
    Ok(Json(Value::Array(features)))
}

async fn get_state(
    State(registry): State<IntrospectionRegistry>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let handle = find(&registry, &name)?;
    let state = answered(&handle, handle.get_state()).await?;
    Ok(Json(state.map_err(ApiError::unavailable)?))
}

async fn dispatch(
    State(registry): State<IntrospectionRegistry>,
    Path(name): Path<String>,
    Json(action): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let handle = find(&registry, &name)?;
    let state = answered(&handle, handle.dispatch_json(action)).await?;
    Ok(Json(state.map_err(ApiError::bad_request)?))
}

#[derive(Deserialize)]
struct HistoryQuery {
    after: Option<u64>,
}

async fn get_history(
    State(registry): State<IntrospectionRegistry>,
    Path(name): Path<String>,
    query: Result<Query<HistoryQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let Query(query) = query.map_err(|rejection| ApiError::bad_request(rejection.body_text()))?;
    let handle = find(&registry, &name)?;
    if let Some(revision) = query.after {
        // A store that stops answering changes nothing, so check that it
        // still answers now and then.
        let wait = async {
            let mut changed = std::pin::pin!(handle.history_changed(revision));
            loop {
                match timeout(CHECK_EVERY, changed.as_mut()).await {
                    Ok(changed) => return changed.map_err(ApiError::unavailable),
                    Err(_) => answered(&handle, handle.ping())
                        .await?
                        .map_err(ApiError::unavailable)?,
                }
            }
        };
        if let Ok(changed) = timeout(HISTORY_WAIT, wait).await {
            changed?;
        }
    }
    let history = answered(&handle, handle.get_history()).await?;
    Ok(Json(history.map_err(ApiError::unavailable)?))
}

/// What the store left when `update` or an effect panicked in the last run,
/// or `null`.
async fn get_crash(
    State(registry): State<IntrospectionRegistry>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let crash = find(&registry, &name)?.crash().cloned();
    Ok(Json(crash.unwrap_or(Value::Null)))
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
    let handle = find(&registry, &name)?;
    let replayed = answered(&handle, handle.replay(query.through)).await?;
    Ok(Json(replayed.map_err(ApiError::bad_request)?))
}

/// What `answer` gives, if the main thread of the store gives it within
/// [`ANSWER_WAIT`].
async fn answered<T>(handle: &StoreHandle, answer: impl Future<Output = T>) -> Result<T, ApiError> {
    timeout(ANSWER_WAIT, answer).await.map_err(|_| {
        ApiError::unavailable(format!(
            "store `{}` did not answer within {} s: its main thread is busy or stuck",
            handle.name(),
            ANSWER_WAIT.as_secs()
        ))
    })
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
    use crate::IntrospectionCommand;
    use crate::tests::fake_store;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use tokio::sync::{mpsc, watch};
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

    /// The host that a client of the default address sends.
    const HOST: &str = "127.0.0.1:3737";

    fn get(uri: &str) -> Request<Body> {
        Request::get(uri)
            .header("host", HOST)
            .body(Body::empty())
            .unwrap()
    }

    fn post(uri: &str, body: &str) -> Request<Body> {
        Request::post(uri)
            .header("host", HOST)
            .header("content-type", "application/json")
            .body(Body::from(body.to_owned()))
            .unwrap()
    }

    /// A store whose main thread is stuck: it takes commands and never
    /// answers. Keep the receiver for as long as it should seem alive.
    fn stuck_store(name: &str) -> (StoreHandle, mpsc::UnboundedReceiver<IntrospectionCommand>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let (revision, revisions) = watch::channel(0);
        std::mem::forget(revision);
        (StoreHandle::new(name, tx, revisions), rx)
    }

    #[tokio::test(start_paused = true)]
    async fn a_store_that_does_not_answer_is_unavailable() {
        let (handle, _commands) = stuck_store("stuck");
        let registry = IntrospectionRegistry::default();
        registry.register(handle);
        let app = router(registry);

        for uri in ["/state/stuck", "/features", "/history/stuck"] {
            let start = tokio::time::Instant::now();
            let (status, body) = call(app.clone(), get(uri)).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{uri}");
            assert_eq!(
                body["error"],
                json!("store `stuck` did not answer within 3 s: its main thread is busy or stuck"),
            );
            assert_eq!(start.elapsed(), ANSWER_WAIT, "{uri}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_for_a_change_ends_soon_after_the_store_stops_answering() {
        let (handle, _commands) = stuck_store("stuck");
        let registry = IntrospectionRegistry::default();
        registry.register(handle);

        let start = tokio::time::Instant::now();
        let (status, _) = call(router(registry), get("/history/stuck?after=0")).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(
            start.elapsed() <= CHECK_EVERY + ANSWER_WAIT,
            "{:?}",
            start.elapsed()
        );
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

    /// `request` with `name` set to `value`, or removed for `None`.
    fn with_header(
        mut request: Request<Body>,
        name: &'static str,
        value: Option<&str>,
    ) -> Request<Body> {
        match value {
            Some(value) => request.headers_mut().insert(name, value.parse().unwrap()),
            None => request.headers_mut().remove(name),
        };
        request
    }

    #[tokio::test]
    async fn only_requests_for_a_loopback_host_are_answered() {
        let app = router(registry());
        for host in [
            "localhost:3737",
            "LOCALHOST",
            "127.0.0.1",
            "127.0.0.2:80",
            "[::1]:3737",
        ] {
            let request = with_header(get("/state/counter"), "host", Some(host));
            assert_eq!(call(app.clone(), request).await.0, StatusCode::OK, "{host}");
        }

        // A page that a rebound DNS name points at this server sends its own
        // name as the host.
        for host in [
            Some("attacker.example:3737"),
            Some("localhost.attacker.example"),
            Some("127.0.0.1.nip.io"),
            None,
        ] {
            for request in [
                get("/state/counter"),
                post("/dispatch/counter", r#""Increment""#),
            ] {
                let request = with_header(request, "host", host);
                let (status, body) = call(app.clone(), request).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{host:?}");
                assert!(body["error"].as_str().unwrap().contains("host"), "{body}");
            }
        }
        assert_eq!(
            call(app, get("/state/counter")).await.1,
            json!({ "count": 0 })
        );
    }

    #[tokio::test]
    async fn requests_from_pages_on_other_sites_are_refused() {
        let app = router(registry());
        let from = |origin| {
            with_header(
                post("/dispatch/counter", r#""Increment""#),
                "origin",
                Some(origin),
            )
        };

        for origin in ["https://attacker.example", "null"] {
            let (status, body) = call(app.clone(), from(origin)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{origin}");
            assert!(body["error"].as_str().unwrap().contains("origin"), "{body}");
        }
        assert_eq!(
            call(app.clone(), get("/state/counter")).await.1,
            json!({ "count": 0 })
        );

        let (status, body) = call(app, from("http://localhost:5173")).await;
        assert_eq!((status, body), (StatusCode::OK, json!({ "count": 1 })));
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

    /// How long `request` took, and the revision of the history it got.
    async fn timed(router: Router, request: Request<Body>) -> (Duration, Value) {
        let start = tokio::time::Instant::now();
        let (status, body) = call(router, request).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        (start.elapsed(), body["revision"].clone())
    }

    #[tokio::test(start_paused = true)]
    async fn history_after_a_revision_waits_for_a_change() {
        let app = router(registry());
        let after = |revision| get(&format!("/history/counter?after={revision}"));

        let (took, revision) = timed(app.clone(), after(0)).await;
        assert!(took >= HISTORY_WAIT, "{took:?}");
        assert_eq!(revision, json!(0));

        let waiting = tokio::spawn(timed(app.clone(), after(0)));
        let delay = HISTORY_WAIT / 2;
        tokio::time::sleep(delay).await;
        assert!(!waiting.is_finished());
        call(app.clone(), post("/dispatch/counter", r#""Increment""#)).await;
        let (took, revision) = waiting.await.unwrap();
        assert!(took >= delay && took < HISTORY_WAIT, "{took:?}");
        assert_eq!(revision, json!(1));

        // A newer revision than the app has is from before it restarted.
        for stale in [0, 7] {
            let (took, revision) = timed(app.clone(), after(stale)).await;
            assert_eq!((took, revision), (Duration::ZERO, json!(1)));
        }

        let (status, body) = call(app, get("/history/counter?after=minus")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["error"].as_str().unwrap().contains("after"), "{body}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn the_server_itself_can_wait_for_a_change() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        serve_on(listener, registry()).unwrap();

        // Revision 7 is not the current one, so the answer comes at once.
        stream
            .write_all(
                b"GET /history/counter?after=7 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    }

    #[tokio::test]
    async fn the_crash_of_the_last_run_is_served() {
        let crash =
            json!({ "history": {}, "panicked": { "action": "Increment", "message": "boom" } });
        let registry = IntrospectionRegistry::default();
        registry.register(fake_store("counter").with_crash(Some(crash.clone())));
        registry.register(fake_store("calm"));
        let app = router(registry);

        assert_eq!(
            call(app.clone(), get("/crash/counter")).await,
            (StatusCode::OK, crash)
        );
        assert_eq!(
            call(app.clone(), get("/crash/calm")).await,
            (StatusCode::OK, Value::Null)
        );
        assert_eq!(call(app, get("/crash/nope")).await.0, StatusCode::NOT_FOUND);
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
