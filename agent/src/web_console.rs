// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

//! `fury-agent web console`: the web environments in a page on 127.0.0.1 --
//! the list with each one's exit and state, batch import from a block of
//! proxy lines, the checks before a start, and the logins that go with each
//! environment (web/README.md).
//!
//! The page calls this server, so the local API's answer to "a page can reach
//! 127.0.0.1" (http.rs) is kept, adapted to a caller that is a page:
//!
//! 1. **A token**, in a 0600 file beside the environments. The address printed
//!    at start carries it in the fragment, which a browser never sends to a
//!    server or in a Referer; the page keeps it in its own storage.
//! 2. **`Origin`, when present, must be this console's own.** A page anywhere
//!    else is refused before the token is compared.
//! 3. **`Host` must be loopback at this port**, against DNS rebinding.
//! 4. **Bound to 127.0.0.1.**
//!
//! The page is static and holds nothing secret, so it is served without the
//! token. Its script is allowed by hash and nothing else: a value that made it
//! into the markup could not run.
//!
//! What it does not do: sign in anywhere. A login is kept for the operator to
//! copy into the environment's browser, with its two-factor code.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};

use crate::web::{self, Account, Refusal};

const PAGE: &str = include_str!("../../web/console/index.html");

/// Whether the desktop's web server answers yet. Its container is up a few
/// seconds before nginx is, and a frame loaded in that gap stays broken.
async fn desktop_answers(port: u16) -> bool {
    use tokio::io::AsyncReadExt;
    let probe = async {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await?;
        s.write_all(b"HEAD / HTTP/1.0\r\n\r\n").await?;
        let mut buf = [0u8; 12];
        let n = s.read(&mut buf).await?;
        Ok::<bool, std::io::Error>(buf[..n].starts_with(b"HTTP/"))
    };
    matches!(
        tokio::time::timeout(std::time::Duration::from_secs(2), probe).await,
        Ok(Ok(true))
    )
}
pub const DEFAULT_PORT: u16 = 35100;

struct State {
    port: u16,
    token: String,
    csp: String,
    vault: Arc<crate::vault::Vault>,
    /// Environments an operation is running on. A second start of the same
    /// one while the first waits for its relay would remove that relay.
    busy: Mutex<HashSet<String>>,
    /// proxies.json and templates.json are read, changed and written whole;
    /// parallel checks of the pool would otherwise drop each other's results.
    files: Mutex<()>,
    /// Screenshots are a `docker exec` each, and a wall of tiles asks for
    /// many at once.
    shots: tokio::sync::Semaphore,
    /// The image download the setup panel started, if any.
    pull: crate::web_setup::PullState,
    /// The last `docker ps`, for the desktop views: a wall of them asks at
    /// once, and on Docker Desktop each ask is a slow trip into its VM.
    recent: tokio::sync::Mutex<Option<(std::time::Instant, web::States)>>,
}

const RECENT_FOR: std::time::Duration = std::time::Duration::from_secs(3);

/// Whether `name`'s desktop can be shown here. States a few seconds old can
/// predate a start that just finished, so a "no" is asked again.
async fn view_feature(st: &State, name: &str) -> anyhow::Result<bool> {
    let states = recent_states(st, false).await?;
    if web::feature_in(&states, name, "view").unwrap_or(false) {
        return Ok(true);
    }
    web::feature_in(&recent_states(st, true).await?, name, "view")
}

/// `docker ps`, or its answer from the last few seconds. Held across the
/// call, so a burst of views makes one.
async fn recent_states(st: &State, fresh: bool) -> anyhow::Result<web::States> {
    let mut slot = st.recent.lock().await;
    if let Some((at, states)) = slot.as_ref().filter(|_| !fresh) {
        if at.elapsed() < RECENT_FOR {
            return Ok(states.clone());
        }
    }
    let states = web::container_states().await?;
    *slot = Some((std::time::Instant::now(), states.clone()));
    Ok(states)
}

struct Busy<'a> {
    st: &'a State,
    name: String,
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.st
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.name);
    }
}

impl State {
    fn claim(&self, name: &str) -> anyhow::Result<Busy<'_>> {
        let fresh = self
            .busy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.to_string());
        if !fresh {
            return Err(Refusal {
                code: "busy",
                message: format!("{name} is busy with another operation"),
            }
            .into());
        }
        Ok(Busy {
            st: self,
            name: name.to_string(),
        })
    }
}

pub(crate) fn token() -> anyhow::Result<String> {
    let dir = web::web_dir()?;
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("console-token");
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let t = existing.trim().to_string();
        if !t.is_empty() {
            return Ok(t);
        }
    }
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let t: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(&path, &t)?;
    fury_platform::perms::owner_only_file(&path)?;
    Ok(t)
}

/// The page's one script, by hash: inline handlers and anything injected
/// into the markup do not run.
fn content_security_policy(page: &str) -> String {
    use base64::Engine;
    use sha2::Digest;
    let script = page
        .split_once("<script>")
        .and_then(|(_, rest)| rest.split_once("</script>"))
        .map(|(s, _)| s)
        .unwrap_or("");
    let hash =
        base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(script.as_bytes()));
    format!(
        "default-src 'none'; script-src 'sha256-{hash}'; style-src 'unsafe-inline'; connect-src 'self'; \
         img-src 'self' data: blob:; frame-src http://127.0.0.1:* http://localhost:*; \
         frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
    )
}

pub async fn run(args: &[String]) -> anyhow::Result<()> {
    let port: u16 = args
        .iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1))
        .map(|p| p.parse())
        .transpose()?
        .unwrap_or(DEFAULT_PORT);
    let listener = TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| {
        anyhow::anyhow!("port {port} on 127.0.0.1 is not free ({e}); pick another with --port")
    })?;
    let port = listener.local_addr()?.port();
    let vault = Arc::new(crate::vault::Vault::open());
    vault.prime();
    let st = Arc::new(State {
        port,
        token: token()?,
        csp: content_security_policy(PAGE),
        vault,
        busy: Mutex::new(HashSet::new()),
        files: Mutex::new(()),
        shots: tokio::sync::Semaphore::new(4),
        pull: Arc::default(),
        recent: tokio::sync::Mutex::new(None),
    });
    println!(
        "Fury web console: http://127.0.0.1:{port}/#token={}",
        st.token
    );
    println!("  The address carries the console's key; do not share it.");
    loop {
        let (stream, _) = listener.accept().await?;
        let st = Arc::clone(&st);
        tokio::spawn(async move {
            if let Err(e) = handle(stream, st).await {
                tracing::debug!(error = %e, "console connection ended");
            }
        });
    }
}

fn host_ok(host: Option<&str>, port: u16) -> bool {
    host.is_some_and(|h| h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"))
}

fn origin_ok(origin: &str, port: u16) -> bool {
    origin == format!("http://127.0.0.1:{port}") || origin == format!("http://localhost:{port}")
}

async fn handle(mut stream: TcpStream, st: Arc<State>) -> anyhow::Result<()> {
    let Some(req) = crate::http::read_request(&mut stream).await? else {
        return Ok(());
    };
    if !host_ok(req.host.as_deref(), st.port) {
        let m = format!("open the console at http://127.0.0.1:{}/", st.port);
        return send_json(
            &mut stream,
            &st,
            403,
            &json!({ "ok": false, "code": "bad_host", "message": m }),
        )
        .await;
    }
    if req.method == "GET" && (req.path == "/" || req.path == "/index.html") {
        return send(
            &mut stream,
            &st,
            200,
            "text/html; charset=utf-8",
            PAGE.as_bytes(),
        )
        .await;
    }
    if !req.path.starts_with("/api/") {
        return send_json(
            &mut stream,
            &st,
            404,
            &json!({ "ok": false, "code": "not_found", "message": "no such page" }),
        )
        .await;
    }
    if req
        .origin
        .as_deref()
        .is_some_and(|o| !origin_ok(o, st.port))
    {
        let body = json!({ "ok": false, "code": "origin", "message": "requests from other pages are refused" });
        return send_json(&mut stream, &st, 403, &body).await;
    }
    let presented = req
        .auth
        .as_deref()
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if !crate::http::constant_time_eq(presented.as_bytes(), st.token.as_bytes()) {
        let body = json!({ "ok": false, "code": "unauthenticated", "message": "open the console with the address it printed" });
        return send_json(&mut stream, &st, 401, &body).await;
    }
    let params: Value = serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
    if req.method == "POST" && req.path == "/api/envs/screenshot" {
        return match screenshot(&st, &params).await {
            Ok(jpeg) => send(&mut stream, &st, 200, "image/jpeg", &jpeg).await,
            Err(e) => {
                let body = json!({ "ok": false, "code": "failed", "message": format!("{e:#}") });
                send_json(&mut stream, &st, 400, &body).await
            }
        };
    }
    // Boxed: start_env is a large future, and this runs on a worker's stack.
    let result = Box::pin(route(&st, &req.method, &req.path, params)).await;
    match result {
        Ok(data) => send_json(&mut stream, &st, 200, &json!({ "ok": true, "data": data })).await,
        Err(e) => {
            let code = e.downcast_ref::<Refusal>().map_or("failed", |r| r.code);
            send_json(
                &mut stream,
                &st,
                400,
                &json!({ "ok": false, "code": code, "message": format!("{e:#}") }),
            )
            .await
        }
    }
}

async fn send_json(
    stream: &mut TcpStream,
    st: &State,
    status: u16,
    body: &Value,
) -> anyhow::Result<()> {
    send(
        stream,
        st,
        status,
        "application/json",
        &serde_json::to_vec(body)?,
    )
    .await
}

async fn send(
    stream: &mut TcpStream,
    st: &State,
    status: u16,
    kind: &str,
    body: &[u8],
) -> anyhow::Result<()> {
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Bad Request",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n\
         Content-Security-Policy: {}\r\nConnection: close\r\n\r\n",
        body.len(),
        st.csp
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await?;
    Ok(())
}

fn str_of<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn bool_of(p: &Value, key: &str, default: bool) -> bool {
    p.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn strings_of(p: &Value, key: &str) -> Option<Vec<String>> {
    p.get(key).and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    })
}

/// A page address as typed: `example.com` is `https://example.com`.
fn normalise_urls(urls: Vec<String>) -> anyhow::Result<Vec<String>> {
    urls.into_iter()
        .map(|u| {
            let u = if u.contains("://") {
                u
            } else {
                format!("https://{u}")
            };
            let parsed = reqwest::Url::parse(&u).map_err(|e| anyhow::anyhow!("{u}: {e}"))?;
            anyhow::ensure!(
                matches!(parsed.scheme(), "http" | "https"),
                "{u}: only http and https pages"
            );
            Ok(parsed.to_string())
        })
        .collect()
}

/// The name of an environment that exists.
fn existing(p: &Value) -> anyhow::Result<String> {
    let name = str_of(p, "name")
        .ok_or_else(|| anyhow::anyhow!("name is required"))?
        .to_string();
    web::ensure_name(&name)?;
    anyhow::ensure!(
        web::env_dir(&name)?.is_dir(),
        "no environment called {name}"
    );
    Ok(name)
}

async fn route(st: &State, method: &str, path: &str, p: Value) -> anyhow::Result<Value> {
    match (method, path) {
        ("GET", "/api/system") => system(st).await,
        ("GET", "/api/setup") => Ok(crate::web_setup::status(Some(&st.pull)).await),
        ("POST", "/api/setup/start-docker") => {
            crate::web_setup::start_docker()?;
            Ok(json!({ "starting": true }))
        }
        ("POST", "/api/setup/pull") => {
            anyhow::ensure!(
                web::docker_version().await.is_ok(),
                "Docker is not running yet"
            );
            let running = st.pull.lock().unwrap_or_else(|e| e.into_inner()).running;
            if !running {
                tokio::spawn(crate::web_setup::pull_missing(
                    Arc::clone(&st.pull),
                    bool_of(&p, "all", false),
                ));
            }
            Ok(json!({ "pulling": true }))
        }
        ("GET", "/api/envs") => envs().await,
        ("POST", "/api/import/preview") => preview(&p),
        ("POST", "/api/envs/create") => create(st, &p).await,
        ("POST", "/api/envs/start") => {
            let name = existing(&p)?;
            let _busy = st.claim(&name)?;
            let opts = web::StartOpts {
                name,
                accept_new_ip: bool_of(&p, "accept_new_ip", false),
                ..Default::default()
            };
            Ok(serde_json::to_value(Box::pin(web::start_env(opts)).await?)?)
        }
        ("POST", "/api/envs/stop") => {
            let name = existing(&p)?;
            let _busy = st.claim(&name)?;
            web::stop_env(&name).await?;
            Ok(json!({ "stopped": name }))
        }
        ("POST", "/api/envs/switch-engine") => {
            let name = existing(&p)?;
            let to = str_of(&p, "engine")
                .ok_or_else(|| anyhow::anyhow!("engine is required"))?
                .to_string();
            anyhow::ensure!(
                web::ENGINES.contains(&to.as_str()),
                "engine: one of {}",
                web::ENGINES.join(", ")
            );
            anyhow::ensure!(
                web::engine_image_present(&to).await,
                "the {to} image is not on this machine yet; download it from the setup panel first"
            );
            anyhow::ensure!(
                web::engine_of(&name)? != to,
                "{name} already runs the {to} engine"
            );
            let _busy = st.claim(&name)?;
            web::stop_env(&name).await?;
            Ok(serde_json::to_value(web::switch_engine(&name, &to)?)?)
        }
        ("POST", "/api/envs/delete") => {
            let name = existing(&p)?;
            let _busy = st.claim(&name)?;
            web::delete_env(&name).await?;
            Ok(json!({ "deleted": name }))
        }
        ("POST", "/api/envs/check") => check(st, &p).await,
        ("POST", "/api/envs/check-proxy") => check_proxy(&p).await,
        ("POST", "/api/envs/selftest") => {
            let name = existing(&p)?;
            let _busy = st.claim(&name)?;
            web::self_test(&name, str_of(&p, "url").unwrap_or("https://example.com/")).await
        }
        ("POST", "/api/envs/update") => update(st, &p).await,
        ("POST", "/api/envs/bulk-update") => bulk_update(st, &p),
        ("POST", "/api/envs/open-url") => {
            let name = existing(&p)?;
            let urls = normalise_urls(strings_of(&p, "urls").unwrap_or_default())?;
            anyhow::ensure!(!urls.is_empty(), "no page to open");
            anyhow::ensure!(urls.len() <= 20, "up to 20 pages at a time");
            web::open_pages(&name, &urls).await?;
            Ok(json!({ "opened": urls.len() }))
        }
        ("POST", "/api/envs/browser") => {
            let name = existing(&p)?;
            let action = str_of(&p, "action").unwrap_or_default().to_string();
            // A restart takes the browser away for a few seconds; a start or
            // stop meanwhile would find it half gone.
            let _busy = if action == "restart" {
                Some(st.claim(&name)?)
            } else {
                None
            };
            web::browser_action(&name, &action).await?;
            Ok(json!({ "done": action }))
        }
        ("POST", "/api/envs/view") => {
            let name = existing(&p)?;
            anyhow::ensure!(
                view_feature(st, &name).await?,
                "{name} was started from an older image; start it again to show it here"
            );
            let port = web::read_meta(&web::env_dir(&name)?)?
                .port
                .ok_or_else(|| anyhow::anyhow!("{name} has no port yet"))?;
            Ok(json!({
                "port": port,
                "path": format!("/fury-view?t={}", web::view_ticket(&name)?),
                "ready": desktop_answers(port).await,
            }))
        }
        ("GET", "/api/proxies") => proxies(st),
        ("POST", "/api/proxies/import") => {
            let _files = lock_files(st);
            let mut pool = crate::web_pool::read_pool()?;
            let r = crate::web_pool::add_lines(
                &mut pool,
                p.get("text").and_then(Value::as_str).unwrap_or(""),
                str_of(&p, "label").unwrap_or(""),
                &strings_of(&p, "tags").unwrap_or_default(),
                str_of(&p, "default_scheme"),
            );
            crate::web_pool::write_pool(&pool)?;
            Ok(serde_json::to_value(r)?)
        }
        ("POST", "/api/proxies/check") => check_pool_proxy(st, &p).await,
        ("POST", "/api/proxies/update") => {
            let id = str_of(&p, "id").ok_or_else(|| anyhow::anyhow!("id is required"))?;
            let _files = lock_files(st);
            let mut pool = crate::web_pool::read_pool()?;
            let current_url = pool
                .proxies
                .iter()
                .find(|x| x.id == id)
                .map(|x| x.url.clone())
                .ok_or_else(|| anyhow::anyhow!("no such proxy in the pool"))?;
            let next_url = if let Some(scheme) = str_of(&p, "scheme") {
                anyhow::ensure!(
                    matches!(scheme, "http" | "https" | "socks5"),
                    "unsupported proxy scheme {scheme:?}"
                );
                let assigned = crate::web_pool::assignments()?;
                anyhow::ensure!(
                    !assigned.contains_key(&current_url),
                    "proxy is already assigned to an environment"
                );
                let candidate = web::with_scheme(&current_url, scheme);
                crate::parse_upstream(&candidate)?;
                anyhow::ensure!(
                    !pool.proxies.iter().any(|x| x.id != id && x.url == candidate),
                    "that proxy address is already in the pool"
                );
                Some(candidate)
            } else {
                None
            };
            let entry = pool
                .proxies
                .iter_mut()
                .find(|x| x.id == id)
                .ok_or_else(|| anyhow::anyhow!("no such proxy in the pool"))?;
            if let Some(u) = next_url {
                if u != entry.url {
                    entry.url = u;
                    entry.last_check = None;
                }
            }
            if let Some(l) = p.get("label").and_then(Value::as_str) {
                entry.label = l.trim().to_string();
            }
            if let Some(t) = strings_of(&p, "tags") {
                entry.tags = t;
            }
            crate::web_pool::write_pool(&pool)?;
            Ok(json!({ "id": id }))
        }
        ("POST", "/api/proxies/delete") => {
            let ids: HashSet<String> = strings_of(&p, "ids")
                .unwrap_or_default()
                .into_iter()
                .collect();
            let _files = lock_files(st);
            let mut pool = crate::web_pool::read_pool()?;
            let before = pool.proxies.len();
            pool.proxies.retain(|x| !ids.contains(&x.id));
            crate::web_pool::write_pool(&pool)?;
            Ok(json!({ "deleted": before - pool.proxies.len() }))
        }
        ("GET", "/api/templates") => {
            let _files = lock_files(st);
            Ok(json!({ "templates": crate::web_pool::read_templates()? }))
        }
        ("POST", "/api/templates/save") => save_template(st, &p),
        ("POST", "/api/templates/delete") => {
            let id = str_of(&p, "id").ok_or_else(|| anyhow::anyhow!("id is required"))?;
            let _files = lock_files(st);
            let mut list = crate::web_pool::read_templates()?;
            list.retain(|t| t.id != id);
            crate::web_pool::write_templates(list)?;
            Ok(json!({ "deleted": id }))
        }
        ("POST", "/api/envs/password") => {
            let name = existing(&p)?;
            Ok(json!({ "user": "fury", "password": web::desktop_password(&name)? }))
        }
        ("POST", "/api/envs/accounts") => accounts(st, &p),
        ("POST", "/api/envs/accounts/save") => save_account(st, &p),
        ("POST", "/api/envs/accounts/delete") => {
            let name = existing(&p)?;
            let _busy = st.claim(&name)?;
            let id = str_of(&p, "id").ok_or_else(|| anyhow::anyhow!("id is required"))?;
            let dir = web::env_dir(&name)?;
            let mut meta = web::read_meta(&dir)?;
            meta.accounts.retain(|a| a.id != id);
            web::write_meta(&dir, &meta)?;
            Ok(json!({ "deleted": id }))
        }
        ("POST", "/api/envs/accounts/totp") => totp(st, &p),
        _ => anyhow::bail!("no such endpoint: {method} {path}"),
    }
}

async fn system(st: &State) -> anyhow::Result<Value> {
    let docker = web::docker_version().await;
    let resources = if docker.is_ok() {
        web::docker_resources().await.ok()
    } else {
        None
    };
    let mut images = Vec::new();
    for image in web::default_images() {
        let present = web::image_present(&image).await;
        images.push(json!({ "image": image, "present": present }));
    }
    Ok(json!({
        "docker": docker.as_ref().ok(),
        "docker_error": docker.as_ref().err().map(|e| format!("{e:#}")),
        "docker_cpus": resources.map(|r| r.0),
        "docker_mem": resources.map(|r| r.1),
        "images": images,
        "sealed": st.vault.available(),
        "data_dir": web::web_dir()?.display().to_string(),
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

async fn envs() -> anyhow::Result<Value> {
    let states = web::container_states().await;
    let docker_error = states.as_ref().err().map(|e| format!("{e:#}"));
    let list: Vec<Value> = web::names()?
        .iter()
        .map(|n| match web::summary(n, states.as_ref().ok()) {
            Ok(s) => serde_json::to_value(s).unwrap_or(Value::Null),
            Err(e) => json!({ "name": n, "status": "error", "error": format!("{e:#}") }),
        })
        .collect();
    Ok(json!({ "envs": list, "docker_error": docker_error }))
}

/// One line of a batch: `proxy`, or `proxy----login----password----2FA`.
/// `----` because the proxy parser already reads `|`, `;`, spaces and tabs as
/// separators inside a proxy (`host:port|user|pass`), and account lists from
/// suppliers use it.
fn preview(p: &Value) -> anyhow::Result<Value> {
    let text = p.get("text").and_then(Value::as_str).unwrap_or("");
    let mut seen: HashSet<String> = HashSet::new();
    let mut lines = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let fields: Vec<&str> = line.split("----").map(str::trim).collect();
        let proxy_field = fields[0];
        let field = |k: usize| {
            fields
                .get(k)
                .copied()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let (proxy, error) = match web::normalise_proxy(proxy_field) {
            Ok(u) => (Some(u), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        let shape = fury_shared::proxy_list::parse_line(proxy_field)
            .ok()
            .map(|p| format!("{:?}", p.shape));
        let totp = field(3);
        let totp_error = totp.as_deref().and_then(|t| {
            fury_shared::totp::Totp::parse(t)
                .err()
                .map(|e| e.to_string())
        });
        let duplicate = proxy.as_ref().is_some_and(|u| !seen.insert(u.clone()));
        lines.push(json!({
            "line": i + 1,
            "display": proxy.as_deref().map_or_else(|| proxy_field.chars().take(60).collect(), web::proxy_display),
            "proxy": proxy,
            "shape": shape,
            "error": error,
            "duplicate": duplicate,
            "username": field(1),
            "password": field(2),
            "totp": totp,
            "totp_error": totp_error,
        }));
    }
    Ok(json!({ "lines": lines }))
}

fn seal_opt(st: &State, v: Option<&str>) -> Option<String> {
    v.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| st.vault.seal(s))
}

fn account_from(st: &State, a: &Value, id: Option<String>) -> anyhow::Result<Account> {
    let totp = match str_of(a, "totp") {
        Some(raw) => Some(
            fury_shared::totp::Totp::parse(raw)
                .map_err(|e| anyhow::anyhow!("2FA: {e}"))?
                .to_uri(),
        ),
        None => None,
    };
    Ok(Account {
        id: id.unwrap_or_else(|| uuid::Uuid::now_v7().to_string()),
        label: str_of(a, "label").unwrap_or_default().to_string(),
        site: str_of(a, "site").unwrap_or_default().to_string(),
        username: str_of(a, "username").unwrap_or_default().to_string(),
        password: seal_opt(st, a.get("password").and_then(Value::as_str)),
        totp: seal_opt(st, totp.as_deref()),
        notes: a
            .get("notes")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    })
}

fn lock_files(st: &State) -> std::sync::MutexGuard<'_, ()> {
    st.files.lock().unwrap_or_else(|e| e.into_inner())
}

fn probe() -> web::Meta {
    web::Meta {
        ip_lock: false,
        ..web::Meta::default()
    }
}

/// A pool proxy's URL, by id.
fn pool_url(st: &State, id: &str) -> anyhow::Result<String> {
    let _files = lock_files(st);
    crate::web_pool::read_pool()?
        .proxies
        .into_iter()
        .find(|x| x.id == id)
        .map(|x| x.url)
        .ok_or_else(|| anyhow::anyhow!("that proxy is no longer in the pool"))
}

/// Keep a check's result on a pool proxy, and the scheme it turned out to
/// speak.
fn record_pool_check(
    st: &State,
    id: &str,
    url: &str,
    record: &web::CheckRecord,
) -> anyhow::Result<()> {
    let _files = lock_files(st);
    let mut pool = crate::web_pool::read_pool()?;
    let taken = pool.proxies.iter().any(|x| x.id != id && x.url == url);
    if let Some(entry) = pool.proxies.iter_mut().find(|x| x.id == id) {
        if !taken {
            entry.url = url.to_string();
        }
        entry.last_check = Some(record.clone());
        crate::web_pool::write_pool(&pool)?;
    }
    Ok(())
}

async fn screenshot(st: &State, p: &Value) -> anyhow::Result<Vec<u8>> {
    let name = existing(p)?;
    let width = p.get("width").and_then(Value::as_u64).unwrap_or(480) as u32;
    let _permit = st.shots.acquire().await?;
    web::screenshot(&name, width).await
}

fn proxies(st: &State) -> anyhow::Result<Value> {
    let _files = lock_files(st);
    let pool = crate::web_pool::read_pool()?;
    let assigned = crate::web_pool::assignments()?;
    let list: Vec<Value> = pool
        .proxies
        .iter()
        .map(|x| {
            json!({
                "id": x.id,
                "display": web::proxy_display(&x.url),
                "label": x.label,
                "tags": x.tags,
                "added_at": x.added_at,
                "last_check": x.last_check,
                "assigned": assigned.get(&x.url).cloned().unwrap_or_default(),
            })
        })
        .collect();
    Ok(json!({ "proxies": list }))
}

async fn check_pool_proxy(st: &State, p: &Value) -> anyhow::Result<Value> {
    let id = str_of(p, "id").ok_or_else(|| anyhow::anyhow!("id is required"))?;
    let url = pool_url(st, id)?;
    let mut c = web::check_exit(&url, &probe(), None).await;
    let mut final_url = url.clone();
    let mut switched = None;
    let mut speaks = None;
    if !c.report.ok {
        speaks = crate::diagnose::speaks_instead(&url, None).await;
        // Not for a proxy an environment already uses: it keeps its own copy,
        // and the two would stop matching.
        let in_use = crate::web_pool::assignments()?.contains_key(&url);
        if let (Some(scheme), true, false) = (speaks, bool_of(p, "fix_scheme", true), in_use) {
            let alt = web::with_scheme(&url, scheme);
            let c2 = web::check_exit(&alt, &probe(), None).await;
            if c2.report.ok {
                final_url = alt;
                c = c2;
                switched = Some(scheme);
            }
        }
    }
    record_pool_check(st, id, &final_url, &c.record)?;
    Ok(json!({
        "record": c.record,
        "steps": c.report.steps,
        "switched": switched,
        "speaks_instead": speaks,
    }))
}

fn save_template(st: &State, p: &Value) -> anyhow::Result<Value> {
    let mut v = p
        .get("template")
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("template is required"))?;
    let id = str_of(&v, "id")
        .map(str::to_string)
        .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
    v["id"] = json!(id);
    for key in ["engine", "os", "canvas"] {
        if v.get(key).and_then(Value::as_str) == Some("") {
            v[key] = Value::Null;
        }
    }
    let mut t: crate::web_pool::Template =
        serde_json::from_value(v).map_err(|e| anyhow::anyhow!("template: {e}"))?;
    t.name = t.name.trim().to_string();
    t.group = t.group.trim().to_string();
    t.start_urls = normalise_urls(t.start_urls)?;
    crate::web_pool::validate(&t)?;
    let _files = lock_files(st);
    let mut list = crate::web_pool::read_templates()?;
    match list.iter_mut().find(|x| x.id == t.id) {
        Some(slot) => *slot = t,
        None => list.push(t),
    }
    crate::web_pool::write_templates(list)?;
    Ok(json!({ "id": id }))
}

/// What a batch edit asks of one environment's meta.json.
fn apply_bulk(meta: &mut web::Meta, p: &Value, urls: Option<&[String]>) {
    if let Some(g) = p.get("group").and_then(Value::as_str) {
        meta.group = g.trim().to_string();
    }
    if let Some(add) = strings_of(p, "add_tags") {
        for t in add {
            if !meta.tags.contains(&t) {
                meta.tags.push(t);
            }
        }
    }
    if let Some(remove) = strings_of(p, "remove_tags") {
        meta.tags.retain(|t| !remove.contains(t));
    }
    if let Some(notes) = p.get("notes").and_then(Value::as_str) {
        meta.notes = notes.to_string();
    }
    if let Some(urls) = urls {
        meta.start_urls = urls.to_vec();
    }
    if let Some(on) = p.get("ip_lock").and_then(Value::as_bool) {
        if !on {
            meta.locked_ip = None;
        }
        meta.ip_lock = on;
    }
}

fn bulk_update(st: &State, p: &Value) -> anyhow::Result<Value> {
    let names = strings_of(p, "names").ok_or_else(|| anyhow::anyhow!("names is required"))?;
    let urls = strings_of(p, "start_urls")
        .map(normalise_urls)
        .transpose()?;
    let mut done = Vec::new();
    let mut failed = Vec::new();
    for name in names {
        let one = || -> anyhow::Result<()> {
            let name = existing(&json!({ "name": name }))?;
            let _busy = st.claim(&name)?;
            let dir = web::env_dir(&name)?;
            let mut meta = web::read_meta(&dir)?;
            apply_bulk(&mut meta, p, urls.as_deref());
            web::write_meta(&dir, &meta)
        };
        match one() {
            Ok(()) => done.push(name),
            Err(e) => failed.push(json!({ "name": name, "error": format!("{e:#}") })),
        }
    }
    Ok(json!({ "done": done, "failed": failed }))
}

async fn create(st: &State, p: &Value) -> anyhow::Result<Value> {
    let pool_id = str_of(p, "proxy_id").map(str::to_string);
    let raw = match &pool_id {
        Some(id) => pool_url(st, id)?,
        None => str_of(p, "proxy")
            .ok_or_else(|| anyhow::anyhow!("proxy is required"))?
            .to_string(),
    };
    let mut proxy = web::normalise_proxy(&raw)?;
    let ip_lock = bool_of(p, "ip_lock", true);
    let account = match p
        .get("account")
        .filter(|a| str_of(a, "username").is_some() || str_of(a, "password").is_some())
    {
        Some(a) => vec![account_from(st, a, None)?],
        None => vec![],
    };
    let start_urls = normalise_urls(strings_of(p, "start_urls").unwrap_or_default())?;

    // Checked before anything is made, so a dead line leaves nothing behind.
    let mut switched = None;
    let mut checked = None;
    if bool_of(p, "check", true) {
        let probe = web::Meta {
            ip_lock: false,
            ..web::Meta::default()
        };
        let mut c = web::check_exit(&proxy, &probe, None).await;
        // Supplier lines say nothing about the protocol; try the other one
        // before calling the line dead (diagnose::speaks_instead).
        if !c.report.ok && bool_of(p, "fix_scheme", true) {
            if let Some(scheme) = crate::diagnose::speaks_instead(&proxy, None).await {
                let alt = web::with_scheme(&proxy, scheme);
                let c2 = web::check_exit(&alt, &probe, None).await;
                if c2.report.ok {
                    proxy = alt;
                    c = c2;
                    switched = Some(scheme);
                }
            }
        }
        if !c.report.ok {
            return Err(Refusal {
                code: "proxy_failed",
                message: format!(
                    "the proxy failed the check ({}); nothing was created",
                    c.record.error.as_deref().unwrap_or("?")
                ),
            }
            .into());
        }
        checked = Some(c);
    }

    let opts = |name: String| web::CreateOpts {
        name,
        proxy: proxy.clone(),
        engine: str_of(p, "engine").map(str::to_string),
        os: str_of(p, "os").map(str::to_string),
        canvas: str_of(p, "canvas").map(str::to_string),
        ip_lock,
        start_urls: start_urls.clone(),
        notes: p
            .get("notes")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        tags: strings_of(p, "tags").unwrap_or_default(),
        group: str_of(p, "group").unwrap_or_default().to_string(),
        accounts: account.clone(),
    };
    let name = match str_of(p, "name") {
        Some(n) => {
            web::create_env(opts(n.to_string()))?;
            n.to_string()
        }
        None => {
            let prefix = str_of(p, "prefix").unwrap_or("env");
            web::ensure_name(&format!("{prefix}-001"))?;
            let mut made = None;
            for n in 1..10_000 {
                let name = format!("{prefix}-{n:03}");
                if web::env_dir(&name)?.exists() {
                    continue;
                }
                match web::create_env(opts(name.clone())) {
                    Ok(_) => {
                        made = Some(name);
                        break;
                    }
                    // Taken between the look and the make, by a parallel line.
                    Err(_) if web::env_dir(&name)?.exists() => continue,
                    Err(e) => return Err(e),
                }
            }
            made.ok_or_else(|| anyhow::anyhow!("no free name with prefix {prefix}"))?
        }
    };
    let dir = web::env_dir(&name)?;
    if let Some(c) = &checked {
        let mut meta = web::read_meta(&dir)?;
        web::record_check(&mut meta, c);
        web::write_meta(&dir, &meta)?;
        if let Some(id) = &pool_id {
            record_pool_check(st, id, &proxy, &c.record)?;
        }
    }
    Ok(json!({
        "name": name,
        "proxy": web::proxy_display(&proxy),
        "switched": switched,
        "check": checked.map(|c| c.record),
    }))
}

async fn check(st: &State, p: &Value) -> anyhow::Result<Value> {
    let name = existing(p)?;
    let _busy = st.claim(&name)?;
    let dir = web::env_dir(&name)?;
    let proxy = web::read_proxy(&name)?.ok_or_else(|| anyhow::anyhow!("{name} has no proxy"))?;
    let mut meta = web::read_meta(&dir)?;
    let env = web::read_env(&dir)?;
    let c = web::check_exit(&proxy, &meta, env.as_ref()).await;
    web::record_check(&mut meta, &c);
    web::write_meta(&dir, &meta)?;
    Ok(json!({
        "record": c.record,
        "steps": c.report.steps,
        "exit": c.report.exit,
        "ip_changed": c.ip_changed,
        "locked_ip": meta.locked_ip,
    }))
}

async fn check_proxy(p: &Value) -> anyhow::Result<Value> {
    let proxy = web::normalise_proxy(
        str_of(p, "proxy").ok_or_else(|| anyhow::anyhow!("proxy is required"))?,
    )?;
    let probe = web::Meta {
        ip_lock: false,
        ..web::Meta::default()
    };
    let c = web::check_exit(&proxy, &probe, None).await;
    let speaks = if c.report.ok {
        None
    } else {
        crate::diagnose::speaks_instead(&proxy, None).await
    };
    Ok(
        json!({ "record": c.record, "steps": c.report.steps, "exit": c.report.exit, "speaks_instead": speaks }),
    )
}

async fn update(st: &State, p: &Value) -> anyhow::Result<Value> {
    let name = existing(p)?;
    let _busy = st.claim(&name)?;
    let pool_id = str_of(p, "proxy_id");
    let new_proxy = match pool_id {
        Some(id) => Some(pool_url(st, id)?),
        None => str_of(p, "proxy").map(str::to_string),
    };
    // The old check describes the old proxy; it goes either way.
    let mut fresh_check = None;
    let changed = new_proxy.is_some();
    if let Some(proxy) = new_proxy {
        let proxy = web::normalise_proxy(&proxy)?;
        if bool_of(p, "check", false) {
            let c = web::check_exit(&proxy, &probe(), None).await;
            if let Some(id) = pool_id {
                record_pool_check(st, id, &proxy, &c.record)?;
            }
            if !c.report.ok {
                return Err(Refusal {
                    code: "proxy_failed",
                    message: format!(
                        "the new proxy failed the check ({}); {name} keeps its old one",
                        c.record.error.as_deref().unwrap_or("?")
                    ),
                }
                .into());
            }
            fresh_check = Some(c.record);
        }
        web::set_proxy(&name, &proxy)?;
    }
    let dir = web::env_dir(&name)?;
    let mut meta = web::read_meta(&dir)?;
    if changed {
        meta.last_check = fresh_check;
    }
    if let Some(g) = p.get("group").and_then(Value::as_str) {
        meta.group = g.trim().to_string();
    }
    if let Some(on) = p.get("ip_lock").and_then(Value::as_bool) {
        if !on {
            meta.locked_ip = None;
        }
        meta.ip_lock = on;
    }
    if bool_of(p, "reset_ip_lock", false) {
        meta.locked_ip = None;
    }
    if let Some(urls) = strings_of(p, "start_urls") {
        meta.start_urls = normalise_urls(urls)?;
    }
    if let Some(notes) = p.get("notes").and_then(Value::as_str) {
        meta.notes = notes.to_string();
    }
    if let Some(tags) = strings_of(p, "tags") {
        meta.tags = tags;
    }
    if let Some(listen) = str_of(p, "listen") {
        anyhow::ensure!(
            matches!(listen, "127.0.0.1" | "0.0.0.0"),
            "listen: 127.0.0.1 (this computer only) or 0.0.0.0 (other devices on the network too)"
        );
        meta.listen = Some(listen.to_string());
    }
    if let Some(port) = p.get("port").and_then(Value::as_u64) {
        let port = u16::try_from(port)
            .ok()
            .filter(|p| *p >= 1024)
            .ok_or_else(|| anyhow::anyhow!("port: 1024-65535"))?;
        let taken = web::names()?.into_iter().filter(|n| n != &name).any(|n| {
            web::env_dir(&n)
                .ok()
                .and_then(|d| web::read_meta(&d).ok())
                .and_then(|m| m.port)
                == Some(port)
        });
        anyhow::ensure!(!taken, "port {port} belongs to another environment");
        meta.port = Some(port);
    }
    web::write_meta(&dir, &meta)?;
    Ok(serde_json::to_value(web::summary(&name, None)?)?)
}

fn accounts(st: &State, p: &Value) -> anyhow::Result<Value> {
    let name = existing(p)?;
    let meta = web::read_meta(&web::env_dir(&name)?)?;
    let open = |v: &Option<String>| v.as_deref().map(|s| st.vault.open_value(s));
    let list: Vec<Value> = meta
        .accounts
        .iter()
        .map(|a| {
            json!({
                "id": a.id, "label": a.label, "site": a.site, "username": a.username,
                "password": open(&a.password), "totp": open(&a.totp), "notes": a.notes,
            })
        })
        .collect();
    Ok(json!({ "accounts": list, "sealed": st.vault.available() }))
}

fn save_account(st: &State, p: &Value) -> anyhow::Result<Value> {
    let name = existing(p)?;
    let _busy = st.claim(&name)?;
    let a = p
        .get("account")
        .ok_or_else(|| anyhow::anyhow!("account is required"))?;
    let dir = web::env_dir(&name)?;
    let mut meta = web::read_meta(&dir)?;
    let id = str_of(a, "id").map(str::to_string);
    let account = account_from(st, a, id.clone())?;
    match id.and_then(|id| meta.accounts.iter_mut().find(|x| x.id == id)) {
        Some(slot) => *slot = account.clone(),
        None => meta.accounts.push(account.clone()),
    }
    web::write_meta(&dir, &meta)?;
    Ok(json!({ "id": account.id }))
}

fn totp(st: &State, p: &Value) -> anyhow::Result<Value> {
    let name = existing(p)?;
    let id = str_of(p, "id").ok_or_else(|| anyhow::anyhow!("id is required"))?;
    let meta = web::read_meta(&web::env_dir(&name)?)?;
    let a = meta
        .accounts
        .iter()
        .find(|a| a.id == id)
        .ok_or_else(|| anyhow::anyhow!("no such login"))?;
    let raw = a
        .totp
        .as_deref()
        .map(|s| st.vault.open_value(s))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("this login has no 2FA seed"))?;
    let t = fury_shared::totp::Totp::parse(&raw).map_err(|e| anyhow::anyhow!("2FA: {e}"))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Ok(json!({
        "code": t.code_at(now),
        "seconds_remaining": t.seconds_remaining(now),
        "next": t.code_at(now + t.seconds_remaining(now)),
    }))
}

#[cfg(test)]
pub fn page_has_title(title: &str) -> bool {
    PAGE.contains(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_console_is_a_host_or_an_origin() {
        assert!(host_ok(Some("127.0.0.1:35100"), 35100));
        assert!(host_ok(Some("localhost:35100"), 35100));
        assert!(!host_ok(Some("127.0.0.1:35101"), 35100));
        assert!(!host_ok(Some("evil.example:35100"), 35100));
        assert!(!host_ok(None, 35100));
        assert!(origin_ok("http://127.0.0.1:35100", 35100));
        assert!(!origin_ok("http://evil.example", 35100));
        assert!(!origin_ok("null", 35100));
    }

    #[test]
    fn the_policy_names_the_pages_script() {
        let csp = content_security_policy("<html><script>alert(1)</script></html>");
        use base64::Engine;
        use sha2::Digest;
        let want =
            base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(b"alert(1)"));
        assert!(csp.contains(&format!("'sha256-{want}'")), "{csp}");
        let scripts = csp
            .split(';')
            .find(|d| d.trim().starts_with("script-src"))
            .unwrap();
        assert!(!scripts.contains("unsafe"), "{scripts}");
        assert!(content_security_policy(PAGE).contains("sha256-"));
    }

    #[test]
    fn batch_lines_split_accounts_from_proxies() {
        let r = preview(&json!({ "text": "# comment\n1.2.3.4:8000:u:p----alice@example.com----pw----JBSWY3DPEHPK3PXP\nbad line\n1.2.3.4:8000:u:p\n" })).unwrap();
        let lines = r["lines"].as_array().unwrap();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["line"], 2);
        assert_eq!(lines[0]["proxy"], "http://u:p@1.2.3.4:8000");
        assert_eq!(lines[0]["username"], "alice@example.com");
        assert_eq!(lines[0]["password"], "pw");
        assert!(lines[0]["totp_error"].is_null());
        assert!(!lines[0]["display"].as_str().unwrap().contains(":p@"));
        assert!(lines[1]["error"].is_string());
        assert_eq!(lines[2]["duplicate"], true);
    }

    #[test]
    fn a_batch_edit_changes_only_what_it_names() {
        let mut m = web::Meta {
            tags: vec!["a".into(), "b".into()],
            group: "g1".into(),
            notes: "keep".into(),
            locked_ip: Some("1.2.3.4".into()),
            ..web::Meta::default()
        };
        apply_bulk(
            &mut m,
            &json!({ "add_tags": ["b", "c"], "remove_tags": ["a"] }),
            None,
        );
        assert_eq!(m.tags, vec!["b", "c"]);
        assert_eq!(m.group, "g1");
        assert_eq!(m.notes, "keep");
        assert!(m.ip_lock);
        apply_bulk(&mut m, &json!({ "group": " g2 ", "ip_lock": false }), None);
        assert_eq!(m.group, "g2");
        assert!(!m.ip_lock);
        assert_eq!(m.locked_ip, None);
        let urls = vec!["https://example.com/".to_string()];
        apply_bulk(&mut m, &json!({}), Some(&urls));
        assert_eq!(m.start_urls, urls);
    }

    #[test]
    fn frames_may_show_local_desktops_only() {
        let csp = content_security_policy(PAGE);
        let frames = csp
            .split(';')
            .find(|d| d.trim().starts_with("frame-src"))
            .unwrap();
        assert_eq!(
            frames.trim(),
            "frame-src http://127.0.0.1:* http://localhost:*"
        );
        assert!(csp.contains("frame-ancestors 'none'"));
    }

    #[test]
    fn page_addresses_get_a_scheme() {
        assert_eq!(
            normalise_urls(vec!["example.com".into()]).unwrap(),
            vec!["https://example.com/"]
        );
        assert!(normalise_urls(vec!["javascript:alert(1)".into()]).is_err());
        assert!(normalise_urls(vec!["file:///etc/passwd".into()]).is_err());
    }
}
