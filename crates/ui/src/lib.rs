#![forbid(unsafe_code)]
//! Local UI: an axum server on 127.0.0.1 with plain HTML forms. No
//! JavaScript. Every route sits behind `guard::guard`.

mod audit;
pub mod clipboard;
mod export;
pub mod facts;
pub mod guard;
pub mod html;
mod requests;
mod sessions;

use axum::Router;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::middleware::from_fn_with_state;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use carryover_store::Store;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub home: PathBuf,
    pub port: u16,
    /// Per-run host label: the UI is served at `<label>.localhost:<port>`, so
    /// the auth cookie (host-only) never goes to another local port.
    pub label: String,
    pub token: String,
    pub csrf: String,
    pub clipboard: Arc<dyn clipboard::Clipboard>,
    pub clears: Arc<clipboard::PendingClears>,
    pub facts_job: Arc<std::sync::Mutex<facts::FactsJob>>,
}

impl AppState {
    /// Fresh random token and CSRF value.
    pub fn new(home: PathBuf, port: u16) -> std::io::Result<AppState> {
        Ok(AppState {
            home,
            port,
            label: carryover_gate::random_hex(8)?,
            token: carryover_gate::random_hex(32)?,
            csrf: carryover_gate::random_hex(32)?,
            clipboard: Arc::new(clipboard::Pbcopy),
            clears: Arc::default(),
            facts_job: Arc::default(),
        })
    }

    /// Fixed values and an in-memory clipboard, for tests.
    pub fn for_test(home: PathBuf, port: u16, token: &str, csrf: &str) -> AppState {
        AppState {
            home,
            port,
            label: "testlabel0000000".into(),
            token: token.into(),
            csrf: csrf.into(),
            clipboard: Arc::new(clipboard::FakeClipboard::default()),
            clears: Arc::default(),
            facts_job: Arc::default(),
        }
    }
}

pub(crate) type Shared = State<Arc<AppState>>;

pub(crate) fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Html(html::page("Not found", "<h1>Not found</h1>")),
    )
        .into_response()
}

pub(crate) fn forbidden_csrf() -> Response {
    (StatusCode::FORBIDDEN, "forbidden: bad csrf token\n").into_response()
}

pub(crate) fn redirect(to: &str) -> Response {
    (StatusCode::SEE_OTHER, [(header::LOCATION, to.to_string())]).into_response()
}

fn server_error() -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Html(html::page(
            "Error",
            "<h1>Something went wrong</h1><p>See logs/ in the store.</p>",
        )),
    )
        .into_response()
}

/// Run `f` with a freshly opened store on a blocking thread. Errors become
/// a 500 page with no detail (details could hold session text).
pub(crate) async fn with_store<F>(state: &Arc<AppState>, f: F) -> Response
where
    F: FnOnce(&Store) -> anyhow::Result<Response> + Send + 'static,
{
    let home = state.home.clone();
    let res = tokio::task::spawn_blocking(move || {
        let st = Store::open(&home)?;
        f(&st)
    })
    .await;
    match res {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            // The kind only: error text could hold session text.
            let kind = if e.downcast_ref::<carryover_store::StoreError>().is_some() {
                "store"
            } else if e.downcast_ref::<carryover_gate::GateError>().is_some() {
                "gate"
            } else {
                "other"
            };
            carryover_store::log_event(&state.home, "ui_error", &[("kind", kind)]);
            server_error()
        }
        Err(_) => {
            carryover_store::log_event(&state.home, "ui_error", &[("kind", "panic")]);
            server_error()
        }
    }
}

async fn root(State(state): Shared) -> Response {
    with_store(&state, |st| {
        let gate = carryover_gate::Gate::new(st, carryover_clean::Redactor::builtin());
        gate.sweep()?;
        let pending = st
            .requests(Some(carryover_format::RequestStatus::Pending), 1)?
            .len();
        Ok(redirect(if pending > 0 {
            "/requests"
        } else {
            "/sessions"
        }))
    })
    .await
}

async fn style() -> Response {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../assets/style.css"),
    )
        .into_response()
}

pub fn router(state: AppState) -> Router {
    let state = Arc::new(state);
    Router::new()
        .route("/", get(root))
        .route("/sessions", get(sessions::list))
        .route("/sessions/{id}", get(sessions::view))
        .route("/sessions/{id}/private", post(sessions::set_private))
        .route("/requests", get(requests::list))
        .route("/requests/{id}", get(requests::detail))
        .route("/requests/{id}/preview", post(requests::preview))
        .route("/requests/{id}/approve", post(requests::approve))
        .route("/requests/{id}/block", post(requests::block))
        .route("/export", get(export::form))
        .route("/export/preview", post(export::preview))
        .route("/export/copy", post(export::copy))
        .route("/audit", get(audit::audit))
        .route("/facts", get(facts::facts_page))
        .route("/facts/run", post(facts::facts_run))
        .route("/static/style.css", get(style))
        .layer(from_fn_with_state(state.clone(), guard::guard))
        .with_state(state)
}

/// Clear the clipboard now if it still holds a pack from this run. Runs at
/// shutdown, so a pack never outlives the UI process.
pub fn clear_pending(state: &AppState) {
    state.clears.flush(state.clipboard.as_ref());
}

/// Ctrl-C, SIGTERM or SIGHUP (terminal window closed).
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let term = signal(SignalKind::terminate());
    let hup = signal(SignalKind::hangup());
    match (term, hup) {
        (Ok(mut term), Ok(mut hup)) => {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
                _ = hup.recv() => {}
            }
        }
        _ => {
            let _ = tokio::signal::ctrl_c().await;
        }
    }
}

/// The UI only ever listens on loopback.
pub fn bind_addr(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct UiFile {
    port: u16,
    pid: u32,
    token: String,
    /// Missing in files from older versions: they then fail the live check.
    #[serde(default)]
    label: String,
}

/// The `Host` the UI is served at.
pub fn ui_host(label: &str, port: u16) -> String {
    format!("{label}.localhost:{port}")
}

fn url_for(host: &str, token: &str, path: &str) -> String {
    let sep = if path.contains('?') { '&' } else { '?' };
    format!("http://{host}{path}{sep}t={token}")
}

fn print_urls(f: &UiFile, path: &str) -> String {
    let url = url_for(&ui_host(&f.label, f.port), &f.token, path);
    println!("Carryover UI: {url}");
    println!(
        "Fallback (if the browser cannot open .localhost): {}",
        url_for(&format!("127.0.0.1:{}", f.port), &f.token, path)
    );
    url
}

fn open_url(url: &str) {
    let _ = std::process::Command::new("open").arg(url).status();
}

/// A UI that is already running, from `ui.json`. The file can be stale and
/// the port reused, so ask the server to prove it knows the token.
fn running(home: &std::path::Path) -> Option<UiFile> {
    use std::io::{Read, Write};
    use std::time::Duration;
    let f: UiFile = serde_json::from_slice(&std::fs::read(home.join("ui.json")).ok()?).ok()?;
    if f.label.is_empty() {
        return None;
    }
    let mut s =
        std::net::TcpStream::connect_timeout(&bind_addr(f.port), Duration::from_millis(300))
            .ok()?;
    s.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(1))).ok()?;
    write!(
        s,
        "GET /?t={} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        f.token,
        ui_host(&f.label, f.port)
    )
    .ok()?;
    let mut buf = Vec::new();
    let _ = s.take(4096).read_to_end(&mut buf);
    let head = String::from_utf8_lossy(&buf).to_ascii_lowercase();
    let ok = head.starts_with("http/1.1 303")
        && head.contains(&format!("set-cookie: {}=", guard::COOKIE));
    ok.then_some(f)
}

#[doc(hidden)]
pub fn running_for_test(home: &std::path::Path) -> Option<u16> {
    running(home).map(|f| f.port)
}

fn write_ui_file(home: &std::path::Path, f: &UiFile) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = home.join("ui.json");
    let _ = std::fs::remove_file(&path);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(&serde_json::to_vec(f)?)?;
    Ok(())
}

/// Start the UI (or reuse a running one) and open `path` in the browser.
pub async fn run(home: PathBuf, port: u16, open_browser: bool, path: &str) -> anyhow::Result<()> {
    Store::open(&home)?;
    if let Some(f) = running(&home) {
        let url = print_urls(&f, path);
        if open_browser {
            open_url(&url);
        }
        return Ok(());
    }
    let listener = tokio::net::TcpListener::bind(bind_addr(port)).await?;
    let port = listener.local_addr()?.port();
    let state = AppState::new(home.clone(), port)?;
    let file = UiFile {
        port,
        pid: std::process::id(),
        token: state.token.clone(),
        label: state.label.clone(),
    };
    write_ui_file(&home, &file)?;
    let url = print_urls(&file, path);
    if open_browser {
        open_url(&url);
    }
    let served = axum::serve(listener, router(state.clone()))
        .with_graceful_shutdown(shutdown_signal())
        .await;
    clear_pending(&state);
    let _ = std::fs::remove_file(home.join("ui.json"));
    served?;
    Ok(())
}

/// `run` on its own tokio runtime, for the CLI.
pub fn run_blocking(
    home: PathBuf,
    port: u16,
    open_browser: bool,
    path: &str,
) -> anyhow::Result<()> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(run(home, port, open_browser, path))
}
