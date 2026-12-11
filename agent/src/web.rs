// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

//! Web-mode environments: the browser runs in a Linux container and is shown
//! as a web page (KasmVNC), so it opens from any device with a browser.
//!
//! Two containers per environment share one network namespace (web/README.md):
//!
//! - `relay` runs `fury-agent relay` on 127.0.0.1:8080 and owns the
//!   namespace's firewall: only the relay's uid may open a connection out.
//!   The browser can reach loopback and answer connections made to it, and
//!   nothing else, so a relay or upstream that fails leaves it with no network
//!   rather than with the host's address. This is the OS-level line docs/05
//!   lists as planned and not built for the app's own profiles.
//! - `browser` runs the engine inside the desktop and has no network of its own.
//!
//! The engine draws the machine once, on first start, and keeps it in the
//! environment's data directory. What depends on the exit -- timezone,
//! position, the WebRTC address -- is resolved again at every start, the way
//! an app profile follows its proxy (docs/05).
//!
//! An environment's directory holds:
//!
//! - `upstream`: the proxy, as typed (0600). The relay container reads it.
//! - `meta.json`: what only this machine reads -- the published port, the IP
//!   lock, the last check, the start pages, notes and the logins (sealed with
//!   the vault key; see vault.rs).
//! - `env.json`: what the browser image's launcher reads, written at start.
//! - `password`, `desktop.env`: the desktop's login.
//! - `data/`: the profile.
//! - `data-<engine>/`: an engine's `data/`, kept while the environment runs
//!   another engine (switch_engine) and brought back on switching back.
//!
//! The web console (web_console.rs) drives the same functions as the CLI.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::process::Command;

/// The relay image's uid. The firewall lets this uid, and no other, out, so
/// the desktop must never run as it.
const RELAY_UID: u32 = 64000;
/// KasmVNC's HTTP port inside the namespace.
const DESKTOP_PORT: u16 = 3000;
/// Desktop ports on this machine are handed out from here, one per
/// environment, and kept in its meta.json so its address does not move.
const FIRST_PORT: u16 = 3000;
const PORT_COUNT: u16 = 1000;
pub const DEFAULT_LISTEN: &str = "127.0.0.1";
/// Every container this module makes carries it, with the environment's name.
const LABEL: &str = "dev.fury.web";
/// On the browser image and copied to its container at start (image_features).
const FEATURES_LABEL: &str = "dev.fury.web.features";
/// `camoufox` (Firefox, web/camoufox) and `chromium` (fingerprint-chromium,
/// web/chromium). An environment keeps its engine from start to start: its
/// profile is that browser's. switch_engine moves it to the other one.
pub const ENGINES: &[&str] = &["camoufox", "chromium"];
pub const DEFAULT_ENGINE: &str = "camoufox";
pub const OSES: &[&str] = &["windows", "macos", "linux"];
/// Camoufox's canvas modes.
pub const CANVAS_MODES: &[&str] = &["firefox", "random"];
/// fingerprint-chromium has one: noise fixed by the environment's seed.
pub const CHROMIUM_CANVAS_MODES: &[&str] = &["seed"];
const NAME_RULE: &str = "a name takes 1-40 characters of a-z, 0-9 and '-', not starting with '-'";

/// `env.json`: what the browser image's launcher reads.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvFile {
    pub name: String,
    pub engine: String,
    /// The OS the environment claims. Fixed at creation: the machine the
    /// engine draws (fonts, GPU, voices) belongs to it.
    pub os: String,
    /// The primary locale, from the exit's country at creation. Fixed, because
    /// the drawn voices speak it; a later exit in another country is reported
    /// at start, not followed.
    pub locale: String,
    /// How canvas and WebGL readback answer: `firefox`, stock Firefox's
    /// per-session noise, or `random`, Camoufox's random data (web/README.md).
    #[serde(default = "default_canvas")]
    pub canvas: String,
    pub created_at: String,
    /// Resolved from the exit at every start.
    pub exit_ip: Option<String>,
    pub country: Option<String>,
    pub timezone: String,
    /// "lat,lng", as the exit check reported it.
    pub location: Option<String>,
    /// Opened when the container starts, not when the launcher brings back a
    /// browser that was closed: that one restores its own session, and pages
    /// passed again would be added to it every time.
    #[serde(default)]
    pub start_urls: Vec<String>,
}

fn default_canvas() -> String {
    "firefox".into()
}

/// The canvas modes an engine has; the first is its default.
pub fn canvas_modes(engine: &str) -> &'static [&'static str] {
    match engine {
        "chromium" => CHROMIUM_CANVAS_MODES,
        _ => CANVAS_MODES,
    }
}

/// The interpreter that runs launch.py in an engine's image.
fn launcher(engine: &str) -> &'static str {
    match engine {
        "chromium" => "/opt/fury-py/bin/python",
        _ => "/opt/camoufox/bin/python",
    }
}

/// The platform an engine's image is published for when it is not every one
/// Docker runs on: fingerprint-chromium has x86_64 Linux builds only, which
/// Docker Desktop on Apple silicon runs under emulation.
pub fn image_platform(engine: &str) -> Option<&'static str> {
    (engine == "chromium").then_some("linux/amd64")
}

/// [`image_platform`] for one of [`default_images`].
pub fn platform_of_image(image: &str) -> Option<&'static str> {
    ENGINES
        .iter()
        .find(|e| browser_image(e) == image)
        .and_then(|e| image_platform(e))
}

/// `meta.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub listen: Option<String>,
    /// Refuse to start when the exit is not `locked_ip`. On unless turned
    /// off: a static or ISP proxy whose address moves is an account seen from
    /// somewhere it has never been, and a rotating one is the case that has to
    /// say so.
    #[serde(default = "yes")]
    pub ip_lock: bool,
    /// The exit the lock holds: the first one seen with the lock on, or the
    /// one the operator accepted last.
    #[serde(default)]
    pub locked_ip: Option<String>,
    /// Asked for at creation, used at the first start; env.json is the record
    /// from then on.
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub engine: Option<String>,
    #[serde(default)]
    pub canvas: Option<String>,
    #[serde(default)]
    pub start_urls: Vec<String>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// One group per environment, for the console's grouped view and its
    /// per-group operations; tags are the free-form part.
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub accounts: Vec<Account>,
    #[serde(default)]
    pub last_check: Option<CheckRecord>,
    #[serde(default)]
    pub created_at: Option<String>,
}

fn yes() -> bool {
    true
}

impl Default for Meta {
    fn default() -> Self {
        Self {
            port: None,
            listen: None,
            ip_lock: true,
            locked_ip: None,
            os: None,
            engine: None,
            canvas: None,
            start_urls: Vec::new(),
            notes: String::new(),
            tags: Vec::new(),
            group: String::new(),
            accounts: Vec::new(),
            last_check: None,
            created_at: None,
        }
    }
}

/// A login that belongs to an environment. Kept for the operator to copy into
/// the browser; nothing here signs in on its own.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Account {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub username: String,
    /// Sealed with the vault key. None is "not stored".
    #[serde(default)]
    pub password: Option<String>,
    /// Sealed; an otpauth:// URI once stored.
    #[serde(default)]
    pub totp: Option<String>,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CheckRecord {
    pub at: String,
    pub ok: bool,
    pub ip: Option<String>,
    pub country: Option<String>,
    pub city: Option<String>,
    pub timezone: Option<String>,
    pub org: Option<String>,
    pub warnings: Vec<Warning>,
    /// The failing step's code (diagnose.rs) and sentence.
    pub error_code: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Warning {
    pub code: String,
    pub message: String,
}

fn warning(code: &str, message: impl Into<String>) -> Warning {
    Warning {
        code: code.into(),
        message: message.into(),
    }
}

/// A start or a check that was stopped on purpose, with a code the console
/// can act on (`ip_changed` offers to accept the new exit).
#[derive(Debug)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refusal {}

pub async fn cmd(args: &[String]) -> anyhow::Result<()> {
    crate::web_setup::fix_path();
    match args.first().map(String::as_str) {
        Some("start") => cli_start(&args[1..]).await,
        Some("stop") => {
            let name = required_name(&args[1..])?;
            stop_env(&name).await?;
            println!("{name}: stopped; its data stays in {}", env_dir(&name)?.join("data").display());
            Ok(())
        }
        Some("engine") => {
            let name = required_name(&args[1..])?;
            let to = opt(&args[1..], "--engine")
                .ok_or_else(|| anyhow::anyhow!("--engine camoufox|chromium is required"))?;
            one_of("engine", &to, ENGINES)?;
            anyhow::ensure!(
                engine_image_present(&to).await,
                "the {to} image is not on this machine yet; `fury-agent web setup` downloads it"
            );
            anyhow::ensure!(engine_of(&name)? != to, "{name} already runs the {to} engine");
            stop_env(&name).await?;
            let s = switch_engine(&name, &to)?;
            println!(
                "{name}: {} -> {}{}{}; start it to use the new engine",
                s.from,
                s.to,
                if s.restored { ", its earlier data restored" } else { ", a new machine is drawn at the next start" },
                if s.cookies_staged { ", Firefox's cookies are imported then" } else { "" }
            );
            Ok(())
        }
        Some("list") => cli_list().await,
        Some("check") => cli_check(&args[1..]).await,
        Some("console") => crate::web_console::run(&args[1..]).await,
        Some("setup") => crate::web_setup::cli_setup(&args[1..]).await,
        Some("open") => crate::web_setup::cli_open(&args[1..]).await,
        _ => anyhow::bail!(
            "usage: fury-agent web start|stop|engine|list|check|console|setup|open; `fury-agent` alone prints the options"
        ),
    }
}

fn opt(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// Names become container names and a directory under the data dir, so they
/// are held to what is safe as both.
pub fn valid_name(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
}

pub fn ensure_name(name: &str) -> anyhow::Result<()> {
    anyhow::ensure!(valid_name(name), "{name:?}: {NAME_RULE}");
    Ok(())
}

fn required_name(args: &[String]) -> anyhow::Result<String> {
    let name = opt(args, "--name").ok_or_else(|| anyhow::anyhow!("--name is required"))?;
    ensure_name(&name)?;
    Ok(name)
}

fn relay_container(name: &str) -> String {
    format!("fury-web-{name}-relay")
}

fn browser_container(name: &str) -> String {
    format!("fury-web-{name}-browser")
}

pub fn web_dir() -> anyhow::Result<PathBuf> {
    Ok(crate::paths::ensure_data_dir()?.join("web"))
}

pub fn env_dir(name: &str) -> anyhow::Result<PathBuf> {
    Ok(web_dir()?.join(name))
}

/// The primary locale for an exit country: the first language a browser
/// installed there sends, from the same table app profiles use.
fn locale_for(country: Option<&str>) -> String {
    let l = country
        .and_then(fury_shared::locale::for_country)
        .unwrap_or(fury_shared::locale::FALLBACK);
    l.languages.first().copied().unwrap_or("en-US").to_string()
}

pub(crate) fn write_secret(path: &Path, body: &str) -> anyhow::Result<()> {
    std::fs::write(path, body)?;
    fury_platform::perms::owner_only_file(path)?;
    Ok(())
}

pub(crate) fn now_rfc3339() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn read_meta(dir: &Path) -> anyhow::Result<Meta> {
    match std::fs::read_to_string(dir.join("meta.json")) {
        Ok(s) => Ok(serde_json::from_str(&s)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Meta::default()),
        Err(e) => Err(e.into()),
    }
}

/// Through a temporary file, so a crash mid-write leaves the old file whole:
/// it holds the logins.
pub fn write_meta(dir: &Path, meta: &Meta) -> anyhow::Result<()> {
    let tmp = dir.join("meta.json.tmp");
    write_secret(&tmp, &serde_json::to_string_pretty(meta)?)?;
    std::fs::rename(&tmp, dir.join("meta.json"))?;
    Ok(())
}

pub fn read_env(dir: &Path) -> anyhow::Result<Option<EnvFile>> {
    match std::fs::read_to_string(dir.join("env.json")) {
        Ok(s) => Ok(Some(serde_json::from_str(&s)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn read_proxy(name: &str) -> anyhow::Result<Option<String>> {
    Ok(read_trimmed(&env_dir(name)?.join("upstream")))
}

/// The proxy with its password left out, for lists.
pub fn proxy_display(proxy: &str) -> String {
    match fury_shared::proxy_list::parse_line(proxy) {
        Ok(p) => match &p.username {
            Some(u) => format!("{}://{}@{}:{}", p.scheme, u, p.host, p.port),
            None => format!("{}://{}:{}", p.scheme, p.host, p.port),
        },
        Err(_) => proxy
            .split_once("://")
            .map_or_else(|| "?".into(), |(s, _)| format!("{s}://…")),
    }
}

/// A proxy line in any shape the batch dialog reads, as the URL the relay
/// takes. Rejects what `parse_upstream` would, so nothing is saved that
/// fails at start.
pub fn normalise_proxy(line: &str) -> anyhow::Result<String> {
    let line = line.trim();
    let url =
        if line == "direct" || line.starts_with("wireguard://") || line.starts_with("mihomo://") {
            line.to_string()
        } else {
            fury_shared::proxy_list::parse_line(line)
                .map_err(|e| anyhow::anyhow!("{e}"))?
                .url()
        };
    anyhow::ensure!(
        url != "direct",
        "a web environment needs a proxy; its traffic leaves through it and nowhere else"
    );
    crate::parse_upstream(&url)?;
    Ok(url)
}

pub fn with_scheme(proxy: &str, scheme: &str) -> String {
    match proxy.split_once("://") {
        Some((_, rest)) => format!("{scheme}://{rest}"),
        None => format!("{scheme}://{proxy}"),
    }
}

pub(crate) fn docker_bin() -> String {
    std::env::var("FURY_DOCKER").unwrap_or_else(|_| "docker".into())
}

/// Runs docker and returns its stdout. The error names the subcommand only:
/// the arguments can carry a password.
pub(crate) async fn docker(args: &[&str]) -> anyhow::Result<String> {
    let out = docker_bytes(args).await?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

async fn docker_bytes(args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let bin = docker_bin();
    let out = Command::new(&bin)
        .args(args)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| anyhow::anyhow!("cannot run {bin}: {e} (is Docker installed and running?)"))?;
    if !out.status.success() {
        anyhow::bail!(
            "{bin} {}: {}",
            args.first().copied().unwrap_or(""),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

async fn container_logs(container: &str) -> String {
    match Command::new(docker_bin())
        .args(["logs", "--tail", "20", container])
        .output()
        .await
    {
        Ok(o) => format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
        Err(e) => e.to_string(),
    }
}

async fn remove(container: &str) -> anyhow::Result<()> {
    match docker(&["rm", "-f", container]).await {
        Ok(_) => Ok(()),
        Err(e) if e.to_string().contains("No such container") => Ok(()),
        Err(e) => Err(e),
    }
}

/// The relay container writes /tmp/fury-ready once its firewall is in place
/// and the relay listens. The browser must not share the namespace before.
async fn wait_ready(container: &str) -> anyhow::Result<()> {
    for _ in 0..60 {
        if docker(&["exec", container, "test", "-f", "/tmp/fury-ready"])
            .await
            .is_ok()
        {
            return Ok(());
        }
        let running = docker(&["inspect", "-f", "{{.State.Running}}", container])
            .await
            .unwrap_or_default();
        if running != "true" {
            anyhow::bail!(
                "the relay container stopped:\n{}",
                container_logs(container).await
            );
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    anyhow::bail!(
        "the relay container was not ready after 30 s:\n{}",
        container_logs(container).await
    )
}

/// The uid and gid the desktop runs as, so files it writes into the bind
/// mount belong to the operator. Docker Desktop maps ownership itself.
fn host_ids(dir: &Path) -> (u32, u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata(dir) {
            return (m.uid(), m.gid());
        }
    }
    let _ = dir;
    (1000, 1000)
}

fn mount(src: &Path, dst: &str, readonly: bool) -> String {
    let mut m = format!("type=bind,src={},dst={dst}", src.display());
    if readonly {
        m.push_str(",readonly");
    }
    m
}

fn relay_image() -> String {
    std::env::var("FURY_WEB_RELAY_IMAGE").unwrap_or_else(|_| "fury-web-relay:latest".into())
}

fn browser_image(engine: &str) -> String {
    std::env::var("FURY_WEB_BROWSER_IMAGE").unwrap_or_else(|_| format!("fury-web-{engine}:latest"))
}

/// The images a start uses unless told otherwise.
pub fn default_images() -> Vec<String> {
    let mut v = vec![relay_image()];
    v.extend(ENGINES.iter().map(|e| browser_image(e)));
    v
}

/// What an image says it supports (its `dev.fury.web.features` label): the
/// console's live view and page opening need the image that has them.
async fn image_features(image: &str) -> String {
    docker(&[
        "image",
        "inspect",
        "--format",
        &format!("{{{{index .Config.Labels \"{FEATURES_LABEL}\"}}}}"),
        image,
    ])
    .await
    .map(|s| s.replace("<no value>", ""))
    .unwrap_or_default()
}

pub async fn image_present(image: &str) -> bool {
    docker(&["image", "inspect", "--format", "{{.Id}}", image])
        .await
        .is_ok()
}

/// The Docker engine's version, or why there is none.
pub async fn docker_version() -> anyhow::Result<String> {
    docker(&["version", "--format", "{{.Server.Version}}"]).await
}

/// CPUs and bytes of memory Docker gives its containers -- on Docker Desktop,
/// the VM's share of the machine, not the machine.
pub async fn docker_resources() -> anyhow::Result<(u32, u64)> {
    let out = docker(&["info", "--format", "{{.NCPU}} {{.MemTotal}}"]).await?;
    let mut f = out.split_whitespace();
    let cpus = f.next().and_then(|v| v.parse().ok());
    let mem = f.next().and_then(|v| v.parse().ok());
    cpus.zip(mem)
        .ok_or_else(|| anyhow::anyhow!("docker info gave no CPU or memory figure: {out}"))
}

/// Every environment on this machine: a directory with a proxy or an
/// env.json. A directory with neither is a start that failed before anything
/// was kept.
pub fn names() -> anyhow::Result<Vec<String>> {
    let dir = web_dir()?;
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let path = entry.path();
        if valid_name(&name)
            && path.is_dir()
            && (path.join("upstream").exists() || path.join("env.json").exists())
        {
            out.push(name);
        }
    }
    out.sort();
    Ok(out)
}

/// Ports handed out in this process whose environment has not written them
/// to its meta yet: two starts at once (the console starts several) would
/// otherwise both see the same port free until the first one's relay binds it.
static PENDING_PORTS: std::sync::Mutex<Vec<(u16, String)>> = std::sync::Mutex::new(Vec::new());

fn port_held_elsewhere(port: u16, me: &str) -> anyhow::Result<bool> {
    Ok(names()?.into_iter().filter(|n| n != me).any(|n| {
        env_dir(&n)
            .ok()
            .and_then(|d| read_meta(&d).ok())
            .and_then(|m| m.port)
            == Some(port)
    }))
}

/// The lowest free desktop port that no other environment holds.
fn allocate_port(listen: &str, me: &str) -> anyhow::Result<u16> {
    let mut pending = PENDING_PORTS.lock().unwrap_or_else(|e| e.into_inner());
    pending.retain(|(_, n)| n != me);
    let mut taken: HashSet<u16> = names()?
        .into_iter()
        .filter(|n| n != me)
        .filter_map(|n| {
            env_dir(&n)
                .ok()
                .and_then(|d| read_meta(&d).ok())
                .and_then(|m| m.port)
        })
        .collect();
    taken.extend(pending.iter().map(|(p, _)| *p));
    let port = (FIRST_PORT..FIRST_PORT + PORT_COUNT)
        .find(|p| !taken.contains(p) && std::net::TcpListener::bind((listen, *p)).is_ok())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "no free port in {FIRST_PORT}-{}",
                FIRST_PORT + PORT_COUNT - 1
            )
        })?;
    pending.push((port, me.to_string()));
    Ok(port)
}

/// What a check found, and whether the IP lock stops a start.
pub struct Checked {
    pub report: crate::diagnose::Report,
    pub record: CheckRecord,
    pub ip_changed: bool,
}

/// The steps a connection takes (diagnose.rs), then what this environment
/// asks of the exit: the address the lock holds, the country it was created
/// in, a timezone to run on.
pub async fn check_exit(proxy: &str, meta: &Meta, previous: Option<&EnvFile>) -> Checked {
    let report = crate::diagnose::run(proxy, None).await;
    let mut warnings: Vec<Warning> = report
        .notes
        .iter()
        .map(|n| warning(n.code, n.detail.clone()))
        .collect();
    let mut ip_changed = false;
    let e = &report.exit;
    if report.ok {
        if e.timezone.is_none() {
            warnings.push(warning(
                "no_timezone",
                "the exit check named no timezone; the environment would run on UTC",
            ));
        }
        if let (Some(was), Some(now)) = (
            previous.and_then(|p| p.country.as_deref()),
            e.country.as_deref(),
        ) {
            if !was.eq_ignore_ascii_case(now) {
                warnings.push(warning(
                    "country_changed",
                    format!(
                        "the exit is in {now}, the environment was created in {was}; its language stays {}",
                        previous.map(|p| p.locale.as_str()).unwrap_or("?")
                    ),
                ));
            }
        }
        if let Some(now) = e.ip.as_deref() {
            if meta.ip_lock {
                if let Some(locked) = meta.locked_ip.as_deref() {
                    ip_changed = locked != now;
                }
            } else if let Some(was) = previous.and_then(|p| p.exit_ip.as_deref()) {
                if was != now {
                    warnings.push(warning(
                        "ip_moved",
                        format!("the exit moved from {was} to {now} (the IP lock is off)"),
                    ));
                }
            }
        }
    }
    let failed = report.steps.iter().find(|s| !s.ok);
    let record = CheckRecord {
        at: now_rfc3339(),
        ok: report.ok && !ip_changed,
        ip: e.ip.clone(),
        country: e.country.clone(),
        city: e.city.clone(),
        timezone: e.timezone.clone(),
        org: e.org.clone(),
        warnings,
        error_code: failed
            .and_then(|s| s.code.map(str::to_string))
            .or_else(|| ip_changed.then(|| "ip_changed".to_string())),
        error: failed
            .map(|s| format!("{}: {}", s.step, s.detail))
            .or_else(|| {
                ip_changed.then(|| {
                    format!(
                        "the exit is {}, the IP lock holds {}",
                        e.ip.as_deref().unwrap_or("?"),
                        meta.locked_ip.as_deref().unwrap_or("?")
                    )
                })
            }),
    };
    Checked {
        report,
        record,
        ip_changed,
    }
}

/// Keep a check's answer, and lock the first exit seen with the lock on.
pub fn record_check(meta: &mut Meta, c: &Checked) {
    meta.last_check = Some(c.record.clone());
    if c.report.ok && meta.ip_lock && meta.locked_ip.is_none() {
        meta.locked_ip = c.report.exit.ip.clone();
    }
}

#[derive(Debug, Default, Clone)]
pub struct StartOpts {
    pub name: String,
    pub proxy: Option<String>,
    pub engine: Option<String>,
    pub os: Option<String>,
    pub canvas: Option<String>,
    pub listen: Option<String>,
    pub port: Option<u16>,
    pub relay_image: Option<String>,
    pub browser_image: Option<String>,
    /// Start on an exit the IP lock does not hold, and lock that one.
    pub accept_new_ip: bool,
}

#[derive(Debug, Serialize)]
pub struct Started {
    pub name: String,
    pub engine: String,
    pub os: String,
    pub locale: String,
    pub canvas: String,
    pub exit_ip: Option<String>,
    pub country: Option<String>,
    pub timezone: String,
    pub listen: String,
    pub port: u16,
    pub url: String,
    pub password_path: String,
    pub data: String,
    pub warnings: Vec<Warning>,
}

fn one_of(what: &str, value: &str, allowed: &[&str]) -> anyhow::Result<()> {
    anyhow::ensure!(
        allowed.contains(&value),
        "{what}: one of {}",
        allowed.join(", ")
    );
    Ok(())
}

pub async fn start_env(o: StartOpts) -> anyhow::Result<Started> {
    let name = o.name.clone();
    ensure_name(&name)?;
    let dir = env_dir(&name)?;
    let existed = dir.exists();
    let upstream_path = dir.join("upstream");
    // An environment that has run before keeps its proxy unless given another.
    let saved_proxy = read_trimmed(&upstream_path);
    let mut meta = read_meta(&dir)?;
    let proxy = match o.proxy.as_deref() {
        Some(p) => normalise_proxy(p)?,
        None => saved_proxy.clone().ok_or_else(|| {
            anyhow::anyhow!("a proxy is required: an environment's traffic leaves through its proxy and nowhere else")
        })?,
    };
    // A proxy changed on purpose is a new exit on purpose.
    if saved_proxy.as_deref().is_some_and(|s| s != proxy) {
        meta.locked_ip = None;
    }
    let previous = read_env(&dir)?;
    let engine = match &previous {
        Some(p) => {
            if let Some(e) = &o.engine {
                anyhow::ensure!(
                    &p.engine == e,
                    "{name} was created with {}; its profile is that engine's",
                    p.engine
                );
            }
            p.engine.clone()
        }
        None => o
            .engine
            .clone()
            .or_else(|| meta.engine.clone())
            .unwrap_or_else(|| DEFAULT_ENGINE.into()),
    };
    one_of("engine", &engine, ENGINES)?;
    let asked_os = o.os.clone().or_else(|| meta.os.clone());
    if let Some(os) = &asked_os {
        one_of("os", os, OSES)?;
    }
    let asked_canvas = o.canvas.clone();
    if let Some(c) = asked_canvas.as_ref().or(meta.canvas.as_ref()) {
        one_of("canvas", c, canvas_modes(&engine))?;
    }
    if let Some(p) = &previous {
        if let Some(os) = &asked_os {
            anyhow::ensure!(
                &p.os == os,
                "{name} was created as {}; the machine it draws belongs to that OS and cannot change",
                p.os
            );
        }
    }
    let listen = o
        .listen
        .clone()
        .or_else(|| meta.listen.clone())
        .unwrap_or_else(|| DEFAULT_LISTEN.into());
    // A stored port another environment also holds is one two starts at once
    // both took (before ports were reserved here); this one gives it up.
    let port = match o.port.or(meta.port) {
        Some(p) if o.port.is_some() || !port_held_elsewhere(p, &name)? => p,
        _ => allocate_port(&listen, &name)?,
    };
    let relay_image = o.relay_image.clone().unwrap_or_else(relay_image);
    let browser_image = o
        .browser_image
        .clone()
        .unwrap_or_else(|| browser_image(&engine));
    // A name with a registry is left to `docker run` to pull.
    anyhow::ensure!(
        browser_image.contains('/') || image_present(&browser_image).await,
        "the {engine} image {browser_image} is not on this machine yet; the console's setup panel (or `fury-agent web setup`) downloads it"
    );

    // Before anything is started: an exit that does not answer is an
    // environment that does not open, not one that opens on a guessed clock.
    let checked = check_exit(&proxy, &meta, previous.as_ref()).await;
    meta.last_check = Some(checked.record.clone());
    if !checked.report.ok {
        if existed {
            write_meta(&dir, &meta)?;
        }
        return Err(Refusal {
            code: "proxy_failed",
            message: format!(
                "the proxy failed the check ({}); nothing was started",
                checked.record.error.as_deref().unwrap_or("?")
            ),
        }
        .into());
    }
    if checked.ip_changed && !o.accept_new_ip {
        if existed {
            write_meta(&dir, &meta)?;
        }
        return Err(Refusal {
            code: "ip_changed",
            message: format!(
                "{name}'s proxy now leaves from {}, and its IP lock holds {}; nothing was started",
                checked.report.exit.ip.as_deref().unwrap_or("?"),
                meta.locked_ip.as_deref().unwrap_or("?")
            ),
        }
        .into());
    }
    let exit = &checked.report.exit;
    if meta.ip_lock {
        meta.locked_ip = exit.ip.clone();
    }
    if let Some(r) = meta.last_check.as_mut() {
        r.ok = true;
        r.error_code = None;
        r.error = None;
    }

    let data = dir.join("data");
    std::fs::create_dir_all(&data)?;
    let _ = fury_platform::perms::owner_only_dir(&dir);

    let timezone = exit.timezone.clone().unwrap_or_else(|| {
        tracing::warn!("launching with UTC: the exit check named no timezone");
        "UTC".into()
    });
    let env = match previous {
        Some(p) => EnvFile {
            exit_ip: exit.ip.clone(),
            country: exit.country.clone(),
            timezone,
            location: exit.location.clone(),
            canvas: asked_canvas.unwrap_or(p.canvas.clone()),
            start_urls: meta.start_urls.clone(),
            ..p
        },
        None => EnvFile {
            name: name.clone(),
            engine: engine.clone(),
            os: asked_os.unwrap_or_else(|| "windows".into()),
            locale: locale_for(exit.country.as_deref()),
            canvas: asked_canvas
                .or_else(|| meta.canvas.clone())
                .unwrap_or_else(|| canvas_modes(&engine)[0].to_string()),
            created_at: meta.created_at.clone().unwrap_or_else(now_rfc3339),
            exit_ip: exit.ip.clone(),
            country: exit.country.clone(),
            timezone,
            location: exit.location.clone(),
            start_urls: meta.start_urls.clone(),
        },
    };
    let env_path = dir.join("env.json");
    std::fs::write(&env_path, serde_json::to_vec_pretty(&env)?)?;
    meta.os = Some(env.os.clone());
    meta.engine = Some(env.engine.clone());
    meta.canvas = Some(env.canvas.clone());
    meta.listen = Some(listen.clone());
    meta.port = Some(port);
    meta.created_at
        .get_or_insert_with(|| env.created_at.clone());
    write_meta(&dir, &meta)?;

    write_secret(&upstream_path, &proxy)?;
    let password_path = dir.join("password");
    let password = desktop_password(&name)?;
    // In a file rather than on docker's command line, which other processes
    // on this machine can read while it runs.
    let desktop_env = dir.join("desktop.env");
    write_secret(
        &desktop_env,
        &format!(
            "CUSTOM_USER=fury\nPASSWORD={password}\nFURY_VIEW_TICKET={}\nFURY_VIEW_COOKIE={}\n",
            view_ticket(&name)?,
            view_cookie(&name)
        ),
    )?;
    let features = format!("{FEATURES_LABEL}={}", image_features(&browser_image).await);

    let (puid, pgid) = host_ids(&data);
    anyhow::ensure!(
        puid != RELAY_UID,
        "this user's uid is {RELAY_UID}, the relay's: the firewall would let the browser out directly"
    );

    let relay = relay_container(&name);
    let browser = browser_container(&name);
    quit_before_remove(&name).await;
    remove(&browser).await?;
    remove(&relay).await?;

    let label = format!("{LABEL}={name}");
    let publish = format!("{listen}:{port}:{DESKTOP_PORT}");
    let upstream_mount = mount(&upstream_path, "/run/fury/upstream", true);
    docker(&[
        "run",
        "-d",
        "--name",
        &relay,
        "--label",
        &label,
        "--cap-add",
        "NET_ADMIN",
        // No IPv6 in the namespace, so no IPv6 rule can be missing.
        "--sysctl",
        "net.ipv6.conf.all.disable_ipv6=1",
        "-p",
        &publish,
        "--mount",
        &upstream_mount,
        &relay_image,
    ])
    .await?;
    if let Err(e) = wait_ready(&relay).await {
        let _ = remove(&relay).await;
        return Err(e);
    }

    let network = format!("container:{relay}");
    let data_mount = mount(&data, "/config", false);
    let env_mount = mount(&env_path, "/fury/env.json", true);
    let desktop_env_arg = desktop_env.display().to_string();
    let puid_env = format!("PUID={puid}");
    let pgid_env = format!("PGID={pgid}");
    let title = format!("TITLE={name}");
    let mut run: Vec<&str> = vec!["run", "-d"];
    if let Some(p) = image_platform(&env.engine) {
        run.extend(["--platform", p]);
    }
    run.extend([
        "--name",
        &browser,
        "--label",
        &label,
        "--label",
        &features,
        "--network",
        &network,
        // The desktop's user is in sudo's group. Root here could take the
        // relay's uid and be let out by the firewall, so nothing in this
        // container may gain privileges after start.
        "--security-opt",
        "no-new-privileges",
        "--shm-size",
        "1g",
        "--env-file",
        &desktop_env_arg,
        "-e",
        &puid_env,
        "-e",
        &pgid_env,
        "-e",
        &title,
        "--mount",
        &data_mount,
        "--mount",
        &env_mount,
        &browser_image,
    ]);
    let started = docker(&run).await;
    if let Err(e) = started {
        let _ = remove(&relay).await;
        return Err(e);
    }

    let host = if listen == "0.0.0.0" {
        "127.0.0.1"
    } else {
        listen.as_str()
    };
    Ok(Started {
        name,
        engine: env.engine,
        os: env.os,
        locale: env.locale,
        canvas: env.canvas,
        exit_ip: env.exit_ip,
        country: env.country,
        timezone: env.timezone,
        url: format!("http://{host}:{port}/"),
        listen,
        port,
        password_path: password_path.display().to_string(),
        data: data.display().to_string(),
        warnings: checked.record.warnings,
    })
}

/// The desktop's password, made on first use.
pub fn desktop_password(name: &str) -> anyhow::Result<String> {
    let path = env_dir(name)?.join("password");
    if let Some(p) = read_trimmed(&path) {
        return Ok(p);
    }
    use rand::{distributions::Alphanumeric, Rng};
    let p: String = rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(20)
        .map(char::from)
        .collect();
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    write_secret(&path, &p)?;
    Ok(p)
}

/// What the console's frame trades for a cookie instead of the desktop's
/// password (web/camoufox/view-auth.sh). Made on first use, like the password.
pub fn view_ticket(name: &str) -> anyhow::Result<String> {
    let path = env_dir(name)?.join("view-ticket");
    if let Some(t) = read_trimmed(&path) {
        return Ok(t);
    }
    use rand::RngCore;
    let mut bytes = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let t: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    write_secret(&path, &t)?;
    Ok(t)
}

/// One cookie name per environment: cookies are kept per host, not per port,
/// so every desktop on 127.0.0.1 sees every other's. nginx reads it as
/// `$cookie_<name>`, which takes no '-'.
pub fn view_cookie(name: &str) -> String {
    format!("fury_v_{}", name.replace('-', "_"))
}

/// The engine an environment was created with, or is to be.
pub fn engine_of(name: &str) -> anyhow::Result<String> {
    let dir = env_dir(name)?;
    Ok(match read_env(&dir)? {
        Some(e) => e.engine,
        None => read_meta(&dir)?
            .engine
            .unwrap_or_else(|| DEFAULT_ENGINE.into()),
    })
}

/// launch.py in the browser container, as the desktop's user on its display.
async fn launch_py(name: &str, args: &[&str], secs: u64) -> anyhow::Result<String> {
    let container = browser_container(name);
    let engine = engine_of(name)?;
    let mut all = vec![
        "exec",
        "-u",
        "abc",
        "-e",
        "HOME=/config",
        "-e",
        "DISPLAY=:1",
        &container,
        launcher(&engine),
        "/opt/fury/launch.py",
    ];
    all.extend_from_slice(args);
    tokio::time::timeout(Duration::from_secs(secs), docker(&all))
        .await
        .map_err(|_| anyhow::anyhow!("the browser did not answer in {secs} s"))?
}

/// Lets the browser quit before its container goes, so its tabs, cookies and
/// saved forms are written out; removing the container ends it mid-write.
/// Best effort: an image without `control`, or a browser that does not
/// answer, is removed as before.
async fn quit_before_remove(name: &str) {
    if has_feature(name, "control").await.unwrap_or(false) {
        if let Err(e) = launch_py(name, &["--quit", "--stay-down"], 40).await {
            tracing::warn!("{name}: the browser did not quit: {e}");
        }
    }
}

/// What the console can ask of a running browser: `reload` the page in
/// front, `restart` the browser (it comes back with its tabs).
pub async fn browser_action(name: &str, action: &str) -> anyhow::Result<()> {
    ensure_name(name)?;
    let args: &[&str] = match action {
        "reload" => &["--reload"],
        "restart" => &["--quit"],
        _ => anyhow::bail!("unknown browser action {action:?}"),
    };
    anyhow::ensure!(
        has_feature(name, "control").await?,
        "{name} was started from an older image; start it again to refresh or restart its browser from the console"
    );
    launch_py(name, args, 40).await?;
    Ok(())
}

pub async fn stop_env(name: &str) -> anyhow::Result<()> {
    ensure_name(name)?;
    quit_before_remove(name).await;
    remove(&browser_container(name)).await?;
    remove(&relay_container(name)).await?;
    Ok(())
}

pub struct CreateOpts {
    pub name: String,
    pub proxy: String,
    pub engine: Option<String>,
    pub os: Option<String>,
    pub canvas: Option<String>,
    pub ip_lock: bool,
    pub start_urls: Vec<String>,
    pub notes: String,
    pub tags: Vec<String>,
    pub group: String,
    pub accounts: Vec<Account>,
}

/// A new environment that has not started yet: its proxy and meta.json.
/// The directory is made with `create_dir`, not `create_dir_all`, so two
/// imports picking the same name cannot both have it.
pub fn create_env(o: CreateOpts) -> anyhow::Result<Meta> {
    ensure_name(&o.name)?;
    let engine = o.engine.as_deref().unwrap_or(DEFAULT_ENGINE);
    one_of("engine", engine, ENGINES)?;
    if let Some(os) = &o.os {
        one_of("os", os, OSES)?;
    }
    if let Some(c) = &o.canvas {
        one_of("canvas", c, canvas_modes(engine))?;
    }
    let proxy = normalise_proxy(&o.proxy)?;
    let dir = env_dir(&o.name)?;
    std::fs::create_dir_all(web_dir()?)?;
    std::fs::create_dir(&dir).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => {
            anyhow::anyhow!("an environment called {} already exists", o.name)
        }
        _ => e.into(),
    })?;
    let _ = fury_platform::perms::owner_only_dir(&dir);
    let meta = Meta {
        ip_lock: o.ip_lock,
        os: o.os,
        engine: o.engine,
        canvas: o.canvas,
        start_urls: o.start_urls,
        notes: o.notes,
        tags: o.tags,
        group: o.group,
        accounts: o.accounts,
        created_at: Some(now_rfc3339()),
        ..Meta::default()
    };
    write_meta(&dir, &meta)?;
    write_secret(&dir.join("upstream"), &proxy)?;
    Ok(meta)
}

/// A new proxy for an environment: kept for the next start, and the IP lock
/// let go so that start locks the new exit.
pub fn set_proxy(name: &str, proxy: &str) -> anyhow::Result<()> {
    let proxy = normalise_proxy(proxy)?;
    let dir = env_dir(name)?;
    anyhow::ensure!(dir.exists(), "no environment called {name}");
    if read_trimmed(&dir.join("upstream")).as_deref() != Some(proxy.as_str()) {
        let mut meta = read_meta(&dir)?;
        meta.locked_ip = None;
        write_meta(&dir, &meta)?;
    }
    write_secret(&dir.join("upstream"), &proxy)
}

/// Where an engine's `data/` waits while the environment runs another one.
fn archived_data(dir: &Path, engine: &str) -> PathBuf {
    dir.join(format!("data-{engine}"))
}

/// Kept at the root of an archived `data/`: what env.json said for that
/// engine, so switching back gives the same settings back.
const ARCHIVE_NOTE: &str = "fury-engine.json";

/// Firefox's cookie database, for the Chrome engine's launcher to import on
/// its first start (web/chromium/launch.py, import_cookies).
const COOKIE_IMPORT: &str = "fury/import/firefox-cookies.sqlite";

#[derive(Debug, Serialize)]
pub struct Switched {
    pub name: String,
    pub from: String,
    pub to: String,
    /// The engine's own data from an earlier switch came back.
    pub restored: bool,
    /// Firefox's cookies wait for the Chrome engine's first start.
    pub cookies_staged: bool,
}

/// Moves a stopped environment to another engine. The current engine's
/// `data/` (profile, identity) is archived whole, never converted; an archive
/// the target engine left earlier comes back as it was, and otherwise the
/// target draws a new machine of the same OS and locale on its next start.
/// From Firefox to Chrome, Firefox's cookies are handed over for import.
pub fn switch_engine(name: &str, to: &str) -> anyhow::Result<Switched> {
    ensure_name(name)?;
    switch_engine_in(&env_dir(name)?, name, to)
}

fn switch_engine_in(dir: &Path, name: &str, to: &str) -> anyhow::Result<Switched> {
    one_of("engine", to, ENGINES)?;
    let dir = dir.to_path_buf();
    anyhow::ensure!(dir.is_dir(), "no environment called {name}");
    let mut meta = read_meta(&dir)?;
    let Some(mut env) = read_env(&dir)? else {
        // Never started: nothing was drawn yet, so this is still a choice.
        let from = meta.engine.clone().unwrap_or_else(|| DEFAULT_ENGINE.into());
        meta.engine = Some(to.into());
        if meta.canvas.as_deref().is_some_and(|c| !canvas_modes(to).contains(&c)) {
            meta.canvas = None;
        }
        write_meta(&dir, &meta)?;
        return Ok(Switched {
            name: name.into(),
            from,
            to: to.into(),
            restored: false,
            cookies_staged: false,
        });
    };
    let from = env.engine.clone();
    anyhow::ensure!(from != to, "{name} already runs the {to} engine");
    let data = dir.join("data");
    let from_archive = archived_data(&dir, &from);
    anyhow::ensure!(
        !from_archive.exists(),
        "{} already exists; move it away before switching {name} again",
        from_archive.display()
    );
    let to_archive = archived_data(&dir, to);

    if data.exists() {
        std::fs::write(
            data.join(ARCHIVE_NOTE),
            serde_json::to_vec_pretty(&json!({ "canvas": env.canvas }))?,
        )?;
        std::fs::rename(&data, &from_archive)
            .with_context(|| format!("could not archive {}", data.display()))?;
    }
    let undo = |e: anyhow::Error| -> anyhow::Error {
        if from_archive.exists() && !data.exists() {
            let _ = std::fs::rename(&from_archive, &data);
        }
        e
    };

    let restored = to_archive.is_dir();
    let mut canvas = canvas_modes(to)[0].to_string();
    let mut cookies_staged = false;
    if restored {
        std::fs::rename(&to_archive, &data)
            .with_context(|| format!("could not restore {}", to_archive.display()))
            .map_err(undo)?;
        let note = data.join(ARCHIVE_NOTE);
        if let Some(c) = std::fs::read(&note)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v["canvas"].as_str().map(str::to_string))
            .filter(|c| canvas_modes(to).contains(&c.as_str()))
        {
            canvas = c;
        }
        let _ = std::fs::remove_file(note);
    } else {
        std::fs::create_dir_all(data.join("fury"))
            .map_err(anyhow::Error::from)
            .map_err(undo)?;
        if from == "camoufox" && to == "chromium" {
            cookies_staged = stage_firefox_cookies(&from_archive.join("profile"), &data)
                .map_err(undo)?;
        }
    }

    env.engine = to.into();
    env.canvas = canvas.clone();
    std::fs::write(dir.join("env.json"), serde_json::to_vec_pretty(&env)?)?;
    meta.engine = Some(to.into());
    meta.canvas = Some(canvas);
    write_meta(&dir, &meta)?;
    Ok(Switched {
        name: name.into(),
        from,
        to: to.into(),
        restored,
        cookies_staged,
    })
}

/// Copies Firefox's cookies where the Chrome engine's launcher looks for
/// them: the database with its write-ahead log (whatever was written since
/// the last checkpoint), and the session file, the only place Firefox keeps
/// session cookies -- it restores them from there. The file a clean quit
/// writes, or else the one it keeps while running. False when there is none.
fn stage_firefox_cookies(profile: &Path, data: &Path) -> anyhow::Result<bool> {
    let dest = data.join(COOKIE_IMPORT);
    let dir = dest.parent().expect("has a parent");
    let mut staged = false;
    for (src, name) in [
        (profile.join("cookies.sqlite"), "firefox-cookies.sqlite"),
        (profile.join("cookies.sqlite-wal"), "firefox-cookies.sqlite-wal"),
    ] {
        if src.is_file() {
            std::fs::create_dir_all(dir)?;
            std::fs::copy(&src, dir.join(name))?;
            staged = true;
        }
    }
    let session = [
        profile.join("sessionstore.jsonlz4"),
        profile.join("sessionstore-backups/recovery.jsonlz4"),
    ]
    .into_iter()
    .find(|p| p.is_file());
    if let Some(s) = session {
        std::fs::create_dir_all(dir)?;
        std::fs::copy(&s, dir.join("firefox-session.jsonlz4"))?;
        staged = true;
    }
    Ok(staged)
}

/// What the Chrome engine's launcher wrote after importing Firefox's cookies.
fn cookie_import(dir: &Path) -> Option<Value> {
    let b = std::fs::read(dir.join("data/fury/cookie-import.json")).ok()?;
    serde_json::from_slice(&b).ok()
}

/// Whether the image an engine starts from is on this machine.
pub async fn engine_image_present(engine: &str) -> bool {
    let image = browser_image(engine);
    image.contains('/') || image_present(&image).await
}
/// Its containers and its directory, profile included.
pub async fn delete_env(name: &str) -> anyhow::Result<()> {
    stop_env(name).await?;
    let dir = env_dir(name)?;
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow::anyhow!("could not remove {}: {e}", dir.display())),
    }
}

#[derive(Debug, Clone, Default)]
pub struct Container {
    pub state: String,
    /// The image's features as the container was started with them.
    pub features: String,
}

const STATES_TIMEOUT: Duration = Duration::from_secs(20);

pub type States = HashMap<String, Container>;

/// `docker ps` for every container this module made, by name.
pub async fn container_states() -> anyhow::Result<States> {
    let filter = format!("label={LABEL}");
    let format = format!("{{{{.Names}}}}\t{{{{.State}}}}\t{{{{.Label \"{FEATURES_LABEL}\"}}}}");
    // Docker Desktop can stop answering when its VM runs out of memory; a
    // request that hangs here would leave the console waiting with no word.
    let out = tokio::time::timeout(
        STATES_TIMEOUT,
        docker(&["ps", "-a", "--filter", &filter, "--format", &format]),
    )
    .await
    .map_err(|_| {
        anyhow::anyhow!(
            "Docker did not answer `docker ps` in {} s; it may be short of memory or CPU",
            STATES_TIMEOUT.as_secs()
        )
    })??;
    Ok(out
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            let name = f.next()?.to_string();
            let state = f.next()?.to_string();
            let features = f.next().unwrap_or("").to_string();
            Some((name, Container { state, features }))
        })
        .collect())
}

/// `running` when both containers run, `stopped` when neither exists, and
/// `broken` for anything between -- a relay that died, a desktop that exited.
pub fn status_of(states: &HashMap<String, Container>, name: &str) -> &'static str {
    let b = states
        .get(&browser_container(name))
        .map(|c| c.state.as_str());
    let r = states.get(&relay_container(name)).map(|c| c.state.as_str());
    match (b, r) {
        (Some("running"), Some("running")) => "running",
        (None, None) => "stopped",
        _ => "broken",
    }
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub name: String,
    pub status: String,
    pub started_before: bool,
    pub engine: String,
    pub os: Option<String>,
    pub canvas: Option<String>,
    pub locale: Option<String>,
    pub created_at: Option<String>,
    pub exit_ip: Option<String>,
    pub country: Option<String>,
    pub timezone: Option<String>,
    pub proxy: String,
    pub listen: String,
    pub port: Option<u16>,
    pub url: Option<String>,
    pub ip_lock: bool,
    pub locked_ip: Option<String>,
    pub last_check: Option<CheckRecord>,
    pub start_urls: Vec<String>,
    pub notes: String,
    pub tags: Vec<String>,
    pub group: String,
    pub accounts: usize,
    /// Engines whose data waits in a `data-<engine>/` archive.
    pub archived: Vec<String>,
    /// The Chrome engine's import of Firefox's cookies, once it ran.
    pub cookie_import: Option<Value>,
    /// What the running desktop supports (`view`, `open`); empty when it is
    /// not running or was started from an older image.
    pub features: Vec<String>,
}

pub fn summary(name: &str, states: Option<&HashMap<String, Container>>) -> anyhow::Result<Summary> {
    let dir = env_dir(name)?;
    let meta = read_meta(&dir)?;
    let env = read_env(&dir)?;
    let listen = meta.listen.clone().unwrap_or_else(|| DEFAULT_LISTEN.into());
    let host = if listen == "0.0.0.0" {
        "127.0.0.1".to_string()
    } else {
        listen.clone()
    };
    Ok(Summary {
        name: name.to_string(),
        status: states.map_or("unknown", |s| status_of(s, name)).to_string(),
        started_before: env.is_some(),
        engine: env.as_ref().map(|e| e.engine.clone()).or(meta.engine.clone()).unwrap_or_else(|| DEFAULT_ENGINE.into()),
        os: env.as_ref().map(|e| e.os.clone()).or(meta.os.clone()),
        canvas: env
            .as_ref()
            .map(|e| e.canvas.clone())
            .or(meta.canvas.clone()),
        locale: env.as_ref().map(|e| e.locale.clone()),
        created_at: meta
            .created_at
            .clone()
            .or_else(|| env.as_ref().map(|e| e.created_at.clone())),
        exit_ip: env.as_ref().and_then(|e| e.exit_ip.clone()),
        country: env.as_ref().and_then(|e| e.country.clone()),
        timezone: env.as_ref().map(|e| e.timezone.clone()),
        proxy: read_trimmed(&dir.join("upstream"))
            .map_or_else(|| "?".into(), |p| proxy_display(&p)),
        url: meta.port.map(|p| format!("http://{host}:{p}/")),
        listen,
        port: meta.port,
        ip_lock: meta.ip_lock,
        locked_ip: meta.locked_ip,
        last_check: meta.last_check,
        start_urls: meta.start_urls,
        notes: meta.notes,
        tags: meta.tags,
        group: meta.group,
        accounts: meta.accounts.len(),
        archived: ENGINES
            .iter()
            .filter(|e| archived_data(&dir, e).is_dir())
            .map(|e| e.to_string())
            .collect(),
        cookie_import: cookie_import(&dir),
        features: states
            .and_then(|s| s.get(&browser_container(name)))
            .filter(|c| c.state == "running")
            .map(|c| {
                c.features
                    .split(',')
                    .map(str::trim)
                    .filter(|f| !f.is_empty() && *f != "<no value>")
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
    })
}

/// Whether the running desktop was started from an image that has `feature`.
pub async fn has_feature(name: &str, feature: &str) -> anyhow::Result<bool> {
    feature_in(&container_states().await?, name, feature)
}

/// [`has_feature`] against states already read.
pub fn feature_in(
    states: &HashMap<String, Container>,
    name: &str,
    feature: &str,
) -> anyhow::Result<bool> {
    anyhow::ensure!(
        status_of(states, name) == "running",
        "{name} is not running"
    );
    Ok(states
        .get(&browser_container(name))
        .is_some_and(|c| c.features.split(',').any(|f| f.trim() == feature)))
}

/// A still of the desktop, JPEG, `width` pixels wide. Taken from the X
/// display inside the container, so no viewer has to be connected.
pub async fn screenshot(name: &str, width: u32) -> anyhow::Result<Vec<u8>> {
    ensure_name(name)?;
    let container = browser_container(name);
    let scale = format!("scale={}:-2", width.clamp(160, 1920));
    let args = [
        "exec",
        "-u",
        "abc",
        &container,
        "ffmpeg",
        "-loglevel",
        "error",
        "-f",
        "x11grab",
        "-draw_mouse",
        "0",
        "-i",
        ":1",
        "-frames:v",
        "1",
        "-vf",
        &scale,
        "-q:v",
        "6",
        "-f",
        "image2",
        "-c:v",
        "mjpeg",
        "-",
    ];
    let shot = tokio::time::timeout(Duration::from_secs(15), docker_bytes(&args))
        .await
        .map_err(|_| anyhow::anyhow!("the screenshot did not finish in 15 s"))??;
    anyhow::ensure!(
        shot.starts_with(&[0xff, 0xd8]),
        "the screenshot came back empty"
    );
    Ok(shot)
}

/// New tabs in the running browser (launch.py --open).
pub async fn open_pages(name: &str, urls: &[String]) -> anyhow::Result<()> {
    ensure_name(name)?;
    anyhow::ensure!(
        has_feature(name, "open").await?,
        "{name} was started from an older image; start it again to open pages from the console"
    );
    let mut args = vec!["--open"];
    args.extend(urls.iter().map(String::as_str));
    launch_py(name, &args, 60).await?;
    Ok(())
}

/// A second, headless copy of the environment's browser opens `url` through
/// the relay and reports what a page sees (launch.py --check), compared with
/// what the environment claims.
pub async fn self_test(name: &str, url: &str) -> anyhow::Result<serde_json::Value> {
    ensure_name(name)?;
    let env =
        read_env(&env_dir(name)?)?.ok_or_else(|| anyhow::anyhow!("{name} has not started yet"))?;
    let container = browser_container(name);
    let args = [
        "exec",
        "-u",
        "abc",
        &container,
        launcher(&env.engine),
        "/opt/fury/launch.py",
        "--check",
        url,
    ];
    let run = docker(&args);
    let out = tokio::time::timeout(Duration::from_secs(150), run)
        .await
        .map_err(|_| anyhow::anyhow!("the self-test did not finish in 150 s"))??;
    let start = out
        .find("\n{")
        .map(|i| i + 1)
        .or_else(|| out.starts_with('{').then_some(0));
    let seen: serde_json::Value = start
        .and_then(|i| serde_json::from_str(&out[i..]).ok())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "the self-test printed no result: {}",
                out.chars().take(400).collect::<String>()
            )
        })?;
    if let Some(e) = seen.get("error").and_then(|v| v.as_str()) {
        anyhow::bail!("the page could not run the test: {e}");
    }
    let s = |k: &str| seen.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let first_language = seen
        .get("languages")
        .and_then(|v| v.get(0))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let item = |key: &str, ok: bool, want: Option<String>, got: Option<String>| serde_json::json!({ "key": key, "ok": ok, "want": want, "got": got });
    let checks = vec![
        item(
            "timezone",
            s("timezone").as_deref() == Some(env.timezone.as_str()),
            Some(env.timezone.clone()),
            s("timezone"),
        ),
        item(
            "language",
            first_language.as_deref() == Some(env.locale.as_str()),
            Some(env.locale.clone()),
            first_language,
        ),
        item(
            "exit_ip",
            env.exit_ip.is_some() && s("exitIp") == env.exit_ip,
            env.exit_ip.clone(),
            s("exitIp"),
        ),
    ];
    Ok(
        serde_json::json!({ "ok": checks.iter().all(|c| c["ok"] == true), "checks": checks, "seen": seen }),
    )
}

async fn cli_start(args: &[String]) -> anyhow::Result<()> {
    let name = required_name(args)?;
    let opts = StartOpts {
        name,
        proxy: opt(args, "--proxy"),
        engine: opt(args, "--engine"),
        os: opt(args, "--os"),
        canvas: opt(args, "--canvas"),
        listen: opt(args, "--listen"),
        port: opt(args, "--port").map(|p| p.parse()).transpose()?,
        relay_image: opt(args, "--relay-image"),
        browser_image: opt(args, "--browser-image"),
        accept_new_ip: args.iter().any(|a| a == "--accept-new-ip"),
    };
    let s = match start_env(opts).await {
        Ok(s) => s,
        Err(e)
            if e.downcast_ref::<Refusal>()
                .is_some_and(|r| r.code == "ip_changed") =>
        {
            anyhow::bail!("{e}. Start again with --accept-new-ip if the change is expected")
        }
        Err(e) => return Err(e),
    };
    for w in &s.warnings {
        eprintln!("note: {}", w.message);
    }
    println!(
        "{}: started ({}, claims {}, locale {}, canvas {})",
        s.name, s.engine, s.os, s.locale, s.canvas
    );
    println!(
        "  exit     {} {} {}",
        s.exit_ip.as_deref().unwrap_or("?"),
        s.country.as_deref().unwrap_or("?"),
        s.timezone
    );
    println!(
        "  open     {}   user fury, password in {}",
        s.url, s.password_path
    );
    println!("  data     {}", s.data);
    Ok(())
}

async fn cli_list() -> anyhow::Result<()> {
    let names = names()?;
    if names.is_empty() {
        println!("no web environments");
        return Ok(());
    }
    let states = container_states().await;
    if let Err(e) = &states {
        eprintln!("note: {e}");
    }
    for n in names {
        let s = summary(&n, states.as_ref().ok())?;
        println!(
            "{:<20} {:<8} {:<8} {:<16} {:<3} {:<22} {}",
            s.name,
            s.status,
            s.os.as_deref().unwrap_or("?"),
            s.exit_ip.as_deref().unwrap_or("-"),
            s.country.as_deref().unwrap_or("-"),
            s.url.as_deref().unwrap_or("-"),
            s.proxy
        );
    }
    Ok(())
}

async fn cli_check(args: &[String]) -> anyhow::Result<()> {
    let (proxy, meta, previous) = match (opt(args, "--name"), opt(args, "--proxy")) {
        (_, Some(p)) => (
            normalise_proxy(&p)?,
            Meta {
                ip_lock: false,
                ..Meta::default()
            },
            None,
        ),
        (Some(name), None) => {
            ensure_name(&name)?;
            let dir = env_dir(&name)?;
            let proxy = read_proxy(&name)?
                .ok_or_else(|| anyhow::anyhow!("no environment called {name}"))?;
            (proxy, read_meta(&dir)?, read_env(&dir)?)
        }
        (None, None) => anyhow::bail!("--name or --proxy is required"),
    };
    let c = check_exit(&proxy, &meta, previous.as_ref()).await;
    for s in &c.report.steps {
        println!(
            "{} {:<7} {}",
            if s.ok { "ok  " } else { "FAIL" },
            s.step,
            s.detail
        );
    }
    if let Some(org) = &c.record.org {
        println!("     network {org}");
    }
    for w in &c.record.warnings {
        println!("note {}: {}", w.code, w.message);
    }
    if c.ip_changed {
        println!("FAIL ip lock: {}", c.record.error.as_deref().unwrap_or(""));
    }
    if !c.record.ok {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_as_containers_and_directories() {
        for ok in ["a", "shop-01", "de-berlin-2"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", "-a", "A", "a_b", "a/b", "..", "a b", &"x".repeat(41)] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn starts_at_once_get_different_ports() {
        let a = allocate_port("127.0.0.1", "zz-port-test-a").unwrap();
        let b = allocate_port("127.0.0.1", "zz-port-test-b").unwrap();
        assert_ne!(a, b);
        // Asking again for the same environment does not hold two.
        assert_eq!(allocate_port("127.0.0.1", "zz-port-test-a").unwrap(), a);
        PENDING_PORTS
            .lock()
            .unwrap()
            .retain(|(_, n)| !n.starts_with("zz-port-test"));
    }

    #[test]
    fn an_env_file_from_before_canvas_modes_reads_as_firefox() {
        let old = r#"{"name":"a","engine":"camoufox","os":"windows","locale":"en-US",
            "created_at":"2026-01-01T00:00:00Z","exit_ip":null,"country":null,
            "timezone":"UTC","location":null}"#;
        let env: EnvFile = serde_json::from_str(old).unwrap();
        assert_eq!(env.canvas, "firefox");
        assert!(env.start_urls.is_empty());
    }

    #[test]
    fn switching_engines_archives_data_restores_it_and_stages_cookies() {
        let dir = std::env::temp_dir().join(format!("fury-switch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data/profile")).unwrap();
        std::fs::create_dir_all(dir.join("data/fury")).unwrap();
        std::fs::write(dir.join("data/fury/identity.json"), "firefox machine").unwrap();
        std::fs::write(dir.join("data/profile/cookies.sqlite"), "db").unwrap();
        std::fs::write(dir.join("data/profile/cookies.sqlite-wal"), "wal").unwrap();
        std::fs::create_dir_all(dir.join("data/profile/sessionstore-backups")).unwrap();
        std::fs::write(dir.join("data/profile/sessionstore-backups/recovery.jsonlz4"), "session").unwrap();
        let env = EnvFile {
            name: "a".into(),
            engine: "camoufox".into(),
            os: "macos".into(),
            locale: "de-DE".into(),
            canvas: "random".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
            exit_ip: None,
            country: None,
            timezone: "UTC".into(),
            location: None,
            start_urls: vec![],
        };
        std::fs::write(dir.join("env.json"), serde_json::to_vec(&env).unwrap()).unwrap();
        write_meta(&dir, &Meta { engine: Some("camoufox".into()), ..Meta::default() }).unwrap();

        let s = switch_engine_in(&dir, "a", "chromium").unwrap();
        assert!(!s.restored && s.cookies_staged);
        let now = read_env(&dir).unwrap().unwrap();
        assert_eq!((now.engine.as_str(), now.canvas.as_str()), ("chromium", "seed"));
        assert_eq!((now.os.as_str(), now.locale.as_str()), ("macos", "de-DE"));
        assert_eq!(read_meta(&dir).unwrap().engine.as_deref(), Some("chromium"));
        // A new machine is drawn: no identity, only the cookies to import.
        assert!(!dir.join("data/fury/identity.json").exists());
        assert_eq!(std::fs::read(dir.join("data").join(COOKIE_IMPORT)).unwrap(), b"db");
        assert_eq!(std::fs::read(dir.join("data/fury/import/firefox-cookies.sqlite-wal")).unwrap(), b"wal");
        assert_eq!(std::fs::read(dir.join("data/fury/import/firefox-session.jsonlz4")).unwrap(), b"session");
        assert!(dir.join("data-camoufox/fury/identity.json").exists());
        assert!(switch_engine_in(&dir, "a", "chromium").is_err());
        assert!(switch_engine_in(&dir, "a", "webkit").is_err());

        std::fs::write(dir.join("data/fury/identity.json"), "chrome machine").unwrap();
        let back = switch_engine_in(&dir, "a", "camoufox").unwrap();
        assert!(back.restored && !back.cookies_staged);
        let now = read_env(&dir).unwrap().unwrap();
        assert_eq!((now.engine.as_str(), now.canvas.as_str()), ("camoufox", "random"));
        assert_eq!(std::fs::read(dir.join("data/fury/identity.json")).unwrap(), b"firefox machine");
        assert!(!dir.join("data").join(ARCHIVE_NOTE).exists());
        assert!(!dir.join("data-camoufox").exists());

        // And forward again: Chrome's own data comes back, no second import.
        let again = switch_engine_in(&dir, "a", "chromium").unwrap();
        assert!(again.restored && !again.cookies_staged);
        assert_eq!(std::fs::read(dir.join("data/fury/identity.json")).unwrap(), b"chrome machine");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_environment_that_never_started_just_changes_its_choice() {
        let dir = std::env::temp_dir().join(format!("fury-switch-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write_meta(&dir, &Meta { canvas: Some("random".into()), ..Meta::default() }).unwrap();
        let s = switch_engine_in(&dir, "b", "chromium").unwrap();
        assert_eq!((s.from.as_str(), s.to.as_str()), ("camoufox", "chromium"));
        let m = read_meta(&dir).unwrap();
        assert_eq!(m.engine.as_deref(), Some("chromium"));
        assert_eq!(m.canvas, None);
        assert!(!dir.join("data").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_engine_has_its_own_canvas_modes_launcher_and_platform() {
        assert_eq!(canvas_modes("camoufox"), ["firefox", "random"]);
        assert_eq!(canvas_modes("chromium"), ["seed"]);
        assert_eq!(launcher("camoufox"), "/opt/camoufox/bin/python");
        assert_eq!(launcher("chromium"), "/opt/fury-py/bin/python");
        assert_eq!(image_platform("camoufox"), None);
        assert_eq!(image_platform("chromium"), Some("linux/amd64"));
        if std::env::var_os("FURY_WEB_BROWSER_IMAGE").is_none() {
            assert_eq!(platform_of_image("fury-web-chromium:latest"), Some("linux/amd64"));
            assert_eq!(platform_of_image("fury-web-camoufox:latest"), None);
            assert_eq!(platform_of_image("fury-web-relay:latest"), None);
        }
        // A meta.json from before engines were chosen at creation.
        let old: Meta = serde_json::from_str(r#"{"os":"windows"}"#).unwrap();
        assert!(old.engine.is_none());
    }

    #[test]
    fn locale_follows_the_exit_country() {
        assert_eq!(locale_for(Some("DE")), "de-DE");
        assert_eq!(locale_for(Some("us")), "en-US");
        assert_eq!(locale_for(None), "en-US");
        assert_eq!(locale_for(Some("??")), "en-US");
    }

    #[test]
    fn a_missing_or_old_meta_locks_the_ip() {
        let m: Meta = serde_json::from_str("{}").unwrap();
        assert!(m.ip_lock);
        assert!(Meta::default().ip_lock);
        let m: Meta = serde_json::from_str(r#"{"ip_lock":false,"port":3005}"#).unwrap();
        assert!(!m.ip_lock);
        assert_eq!(m.port, Some(3005));
    }

    #[test]
    fn supplier_lines_become_relay_urls() {
        assert_eq!(
            normalise_proxy("1.2.3.4:1080:u:p").unwrap(),
            "http://u:p@1.2.3.4:1080"
        );
        assert_eq!(
            normalise_proxy("socks5://u:p@h.example:1080").unwrap(),
            "socks5://u:p@h.example:1080"
        );
        assert!(normalise_proxy("direct").is_err());
        assert!(normalise_proxy("nonsense").is_err());
    }

    #[test]
    fn the_password_is_left_out_of_lists() {
        let d = proxy_display("socks5://alice:s3cret@h.example:1080");
        assert_eq!(d, "socks5://alice@h.example:1080");
        assert!(!proxy_display("http://a:s3cret@h:1").contains("s3cret"));
    }

    #[test]
    fn a_scheme_is_swapped_in_place() {
        assert_eq!(with_scheme("http://u:p@h:1", "socks5"), "socks5://u:p@h:1");
    }

    #[test]
    fn status_needs_both_containers() {
        let c = |state: &str| Container {
            state: state.to_string(),
            features: String::new(),
        };
        let mut s = HashMap::new();
        assert_eq!(status_of(&s, "a"), "stopped");
        s.insert(relay_container("a"), c("running"));
        assert_eq!(status_of(&s, "a"), "broken");
        s.insert(browser_container("a"), c("running"));
        assert_eq!(status_of(&s, "a"), "running");
        s.insert(browser_container("a"), c("exited"));
        assert_eq!(status_of(&s, "a"), "broken");
    }

    #[test]
    fn view_cookies_are_per_environment_and_nginx_safe() {
        assert_eq!(view_cookie("shop-001"), "fury_v_shop_001");
        assert!(view_cookie("a-b-c")
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_'));
        assert_ne!(view_cookie("shop-1"), view_cookie("shop-2"));
    }

    #[test]
    fn a_meta_from_before_groups_has_none() {
        let m: Meta = serde_json::from_str("{}").unwrap();
        assert_eq!(m.group, "");
    }
}
