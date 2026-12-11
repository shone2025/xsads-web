// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

//! Getting a computer ready for web mode, and keeping the console at hand
//! (web/installer/README.md).
//!
//! - **Where Docker is.** Docker Desktop puts its command-line tools in a
//!   directory a login item or a double-clicked launcher often does not have on
//!   PATH, and `docker pull` also needs the credential helper beside it, so
//!   that directory is added to PATH rather than one binary being found.
//! - **The published images.** CI builds them for amd64 and arm64 and pushes
//!   them to a registry under this agent's version
//!   (.github/workflows/web-release.yml). A pull is tagged with the local
//!   names the rest of web mode uses, so a machine that builds its own images
//!   and one that pulls them run the same code.
//! - **`fury-agent web open`**, what the desktop icon and the login item run:
//!   start the console if it is not already answering, then open its page.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::web;

/// Where the images are published unless FURY_WEB_REGISTRY says otherwise.
/// A release build is told its own repository's (web-release.yml), so a fork
/// that publishes its images pulls them and not this repository's.
pub const DEFAULT_REGISTRY: &str = match option_env!("FURY_WEB_REGISTRY_DEFAULT") {
    Some(r) => r,
    None => "ghcr.io/shone2025",
};
/// Set by CI on both images; a locally built image has it empty.
pub const VERSION_LABEL: &str = "dev.fury.web.version";

fn registry() -> String {
    std::env::var("FURY_WEB_REGISTRY")
        .ok()
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_REGISTRY.into())
        .trim()
        .trim_end_matches('/')
        .to_string()
}

fn version() -> String {
    std::env::var("FURY_WEB_IMAGE_TAG")
        .ok()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").into())
}

/// Where a local image name is published: `fury-web-relay:latest` comes from
/// `<registry>/fury-web-relay:<version>`. A name that already carries a
/// registry (FURY_WEB_*_IMAGE set to one) is pulled as it is.
pub fn source_of(local: &str, registry: &str, version: &str) -> String {
    let repo = local.rsplit_once(':').map(|(r, _)| r).unwrap_or(local);
    if repo.contains('/') {
        local.to_string()
    } else {
        format!("{registry}/{repo}:{version}")
    }
}

// ---------- Docker ----------

fn docker_exe() -> &'static str {
    if cfg!(windows) {
        "docker.exe"
    } else {
        "docker"
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

/// Directories Docker Desktop keeps `docker` and its helpers in.
fn docker_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(target_os = "macos") {
        v.push(PathBuf::from("/usr/local/bin"));
        v.push(PathBuf::from("/opt/homebrew/bin"));
        v.push(home().join(".docker/bin"));
        v.push(PathBuf::from(
            "/Applications/Docker.app/Contents/Resources/bin",
        ));
        v.push(home().join("Applications/Docker.app/Contents/Resources/bin"));
    }
    if cfg!(windows) {
        if let Ok(pf) = std::env::var("ProgramFiles") {
            v.push(PathBuf::from(pf).join(r"Docker\Docker\resources\bin"));
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            v.push(PathBuf::from(local).join(r"Programs\DockerDesktop\resources\bin"));
        }
    }
    v
}

/// Docker Desktop itself, to start it when its engine is not running.
fn docker_desktop() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if cfg!(target_os = "macos") {
        candidates.push(PathBuf::from("/Applications/Docker.app"));
        candidates.push(home().join("Applications/Docker.app"));
    }
    if cfg!(windows) {
        if let Ok(pf) = std::env::var("ProgramFiles") {
            candidates.push(PathBuf::from(pf).join(r"Docker\Docker\Docker Desktop.exe"));
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            candidates
                .push(PathBuf::from(local).join(r"Programs\DockerDesktop\Docker Desktop.exe"));
        }
    }
    candidates.into_iter().find(|p| p.exists())
}

/// Puts Docker Desktop's tool directory on PATH when `docker` is not already
/// there. Called before anything in web mode runs docker, while the agent is
/// still the only thing reading its environment.
pub fn fix_path() {
    if std::env::var_os("FURY_DOCKER").is_some() || docker_on_path() {
        return;
    }
    let mut paths: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let Some(dir) = docker_dirs()
        .into_iter()
        .find(|d| d.join(docker_exe()).exists())
    else {
        return;
    };
    paths.push(dir);
    if let Ok(joined) = std::env::join_paths(paths) {
        std::env::set_var("PATH", joined);
    }
}

fn docker_on_path() -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(docker_exe()).is_file()))
        .unwrap_or(false)
}

fn docker_installed() -> bool {
    std::env::var_os("FURY_DOCKER").is_some() || docker_on_path() || docker_desktop().is_some()
}

/// Where to get Docker Desktop for this machine.
fn download_url() -> &'static str {
    if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "https://desktop.docker.com/mac/main/arm64/Docker.dmg"
        } else {
            "https://desktop.docker.com/mac/main/amd64/Docker.dmg"
        }
    } else if cfg!(windows) {
        "https://desktop.docker.com/win/main/amd64/Docker%20Desktop%20Installer.exe"
    } else {
        "https://docs.docker.com/engine/install/"
    }
}

/// Opens Docker Desktop. Its engine takes from a few seconds to a minute to
/// answer, and its first run asks to accept its terms.
pub fn start_docker() -> anyhow::Result<()> {
    let Some(app) = docker_desktop() else {
        if cfg!(any(target_os = "macos", windows)) {
            anyhow::bail!(
                "Docker Desktop is not installed; get it from {}",
                download_url()
            );
        }
        anyhow::bail!("start the Docker service: sudo systemctl start docker");
    };
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg("-g").arg("-a").arg(&app);
        c
    } else {
        std::process::Command::new(&app)
    };
    hide_window(&mut cmd);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| anyhow::anyhow!("cannot start {}: {e}", app.display()))?;
    Ok(())
}

/// No console window for a child of a process that has none (Windows); the
/// child shares the hidden one, so what it starts in turn shows none either.
fn hide_window(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = cmd;
}

// ---------- images ----------

async fn image_label(image: &str, label: &str) -> Option<String> {
    web::docker(&[
        "image",
        "inspect",
        "--format",
        &format!("{{{{index .Config.Labels \"{label}\"}}}}"),
        image,
    ])
    .await
    .ok()
    .map(|s| s.replace("<no value>", "").trim().to_string())
}

#[derive(Debug, Serialize)]
pub struct ImageState {
    pub image: String,
    pub source: String,
    pub present: bool,
    /// The version CI stamped on it; empty for an image built on this machine.
    pub version: String,
    /// Present and published for another agent version.
    pub outdated: bool,
    /// Pulled for this platform rather than Docker's own (web::image_platform).
    pub platform: Option<&'static str>,
}

pub async fn images() -> Vec<ImageState> {
    let (reg, want) = (registry(), version());
    let mut out = Vec::new();
    for image in web::default_images() {
        let version = image_label(&image, VERSION_LABEL).await;
        let present = version.is_some();
        let version = version.unwrap_or_default();
        out.push(ImageState {
            source: source_of(&image, &reg, &want),
            outdated: present && !version.is_empty() && version != want,
            platform: web::platform_of_image(&image),
            image,
            present,
            version,
        });
    }
    out
}

/// What a pull is doing, for the console to show. Progress is in layers:
/// docker reports no byte counts when its output is not a terminal, so the
/// browser image's one large layer holds the count still for a while.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Pull {
    pub running: bool,
    pub image: Option<String>,
    pub layers: usize,
    pub layers_done: usize,
    pub done: Vec<String>,
    pub error: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

pub type PullState = Arc<Mutex<Pull>>;

fn lock(p: &PullState) -> std::sync::MutexGuard<'_, Pull> {
    p.lock().unwrap_or_else(|e| e.into_inner())
}

/// Counts what one line of `docker pull` says about its layers.
fn count_layer(line: &str, seen: &mut std::collections::HashMap<String, bool>) {
    let Some((id, what)) = line.split_once(": ") else {
        return;
    };
    let id = id.trim();
    if id.len() < 8 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return;
    }
    let done = matches!(what.trim(), "Pull complete" | "Already exists");
    let entry = seen.entry(id.to_string()).or_insert(false);
    *entry |= done;
}

/// Pulls every image that is missing or outdated and tags it with its local
/// name. Returns when done; the state says how it went.
pub async fn pull_missing(state: PullState, all: bool) {
    {
        let mut p = lock(&state);
        if p.running {
            return;
        }
        *p = Pull {
            running: true,
            started_at: Some(web::now_rfc3339()),
            ..Pull::default()
        };
    }
    let result = async {
        for img in images().await {
            if img.present && !img.outdated && !all {
                lock(&state).done.push(img.image.clone());
                continue;
            }
            pull_one(&state, &img.source, img.platform).await?;
            if img.source != img.image {
                web::docker(&["tag", &img.source, &img.image]).await?;
            }
            lock(&state).done.push(img.image.clone());
        }
        anyhow::Ok(())
    }
    .await;
    let mut p = lock(&state);
    p.running = false;
    p.image = None;
    p.finished_at = Some(web::now_rfc3339());
    if let Err(e) = result {
        p.error = Some(format!("{e:#}"));
    }
}

async fn pull_one(
    state: &PullState,
    source: &str,
    platform: Option<&str>,
) -> anyhow::Result<()> {
    {
        let mut p = lock(state);
        p.image = Some(source.to_string());
        p.layers = 0;
        p.layers_done = 0;
    }
    let mut child = tokio::process::Command::new(web::docker_bin())
        .arg("pull")
        .args(platform.map(|p| ["--platform", p]).into_iter().flatten())
        .arg(source)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            anyhow::anyhow!("cannot run docker: {e} (is Docker installed and running?)")
        })?;
    let mut stderr = child.stderr.take();
    let mut lines = BufReader::new(child.stdout.take().expect("piped")).lines();
    let mut seen = std::collections::HashMap::new();
    while let Some(line) = lines.next_line().await? {
        count_layer(&line, &mut seen);
        let mut p = lock(state);
        p.layers = seen.len();
        p.layers_done = seen.values().filter(|d| **d).count();
    }
    let mut err = String::new();
    if let Some(s) = stderr.as_mut() {
        let _ = s.read_to_string(&mut err).await;
    }
    let status = child.wait().await?;
    anyhow::ensure!(
        status.success(),
        "docker pull {source}: {}",
        err.trim().lines().last().unwrap_or("failed")
    );
    Ok(())
}

/// Docker and the images, as the console's setup panel and `web setup` show
/// them.
pub async fn status(pull: Option<&PullState>) -> Value {
    let engine = web::docker_version().await;
    let images = if engine.is_ok() {
        images().await
    } else {
        Vec::new()
    };
    let ready =
        engine.is_ok() && !images.is_empty() && images.iter().all(|i| i.present && !i.outdated);
    json!({
        "ready": ready,
        "docker": {
            "installed": docker_installed(),
            "running": engine.is_ok(),
            "version": engine.as_ref().ok(),
            "error": engine.as_ref().err().map(|e| format!("{e:#}")),
            "can_start": docker_desktop().is_some(),
            "download_url": download_url(),
        },
        "images": images,
        "registry": registry(),
        "version": version(),
        "pull": pull.map(|p| lock(p).clone()),
    })
}

// ---------- CLI ----------

/// `fury-agent web setup [--check] [--all]`: what is missing, then Docker
/// started and the images pulled.
pub async fn cli_setup(args: &[String]) -> anyhow::Result<()> {
    let check_only = args.iter().any(|a| a == "--check");
    let all = args.iter().any(|a| a == "--all");
    if web::docker_version().await.is_err() {
        anyhow::ensure!(
            docker_installed(),
            "Docker is not installed; get Docker Desktop from {}",
            download_url()
        );
        anyhow::ensure!(!check_only, "Docker is installed but not running");
        println!("starting Docker Desktop…");
        start_docker()?;
        let mut up = false;
        for _ in 0..90 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if web::docker_version().await.is_ok() {
                up = true;
                break;
            }
        }
        anyhow::ensure!(
            up,
            "Docker Desktop did not answer within 3 minutes; open it once by hand (its first run asks to accept its terms)"
        );
    }
    println!("Docker {}", web::docker_version().await?);
    let list = images().await;
    for i in &list {
        let state = match (i.present, i.outdated) {
            (false, _) => "missing".to_string(),
            (true, true) => format!("version {} (this agent wants {})", i.version, version()),
            (true, false) if i.version.is_empty() => "present (built here)".to_string(),
            (true, false) => format!("present, version {}", i.version),
        };
        println!("  {:<28} {state}", i.image);
    }
    let needed = list.iter().any(|i| !i.present || i.outdated) || all;
    if check_only || !needed {
        return Ok(());
    }
    let state: PullState = Arc::default();
    let job = tokio::spawn(pull_missing(Arc::clone(&state), all));
    let mut last = String::new();
    while !job.is_finished() {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let p = lock(&state).clone();
        let line = match &p.image {
            Some(img) => format!("pulling {img}: {}/{} layers", p.layers_done, p.layers),
            None => String::new(),
        };
        if !line.is_empty() && line != last {
            println!("{line}");
            last = line;
        }
    }
    job.await?;
    let p = lock(&state).clone();
    if let Some(e) = p.error {
        anyhow::bail!(e);
    }
    println!("ready: {}", p.done.join(", "));
    Ok(())
}

/// Whether the Fury console answers on this port: its page's title, not just
/// an open port, so another program there is not mistaken for it.
pub async fn console_answers(port: u16) -> bool {
    let probe = async {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        s.write_all(format!("GET / HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes())
            .await?;
        let mut buf = vec![0u8; 8192];
        let mut got = 0;
        while got < buf.len() {
            let n = s.read(&mut buf[got..]).await?;
            if n == 0 {
                break;
            }
            got += n;
        }
        Ok::<bool, std::io::Error>(String::from_utf8_lossy(&buf[..got]).contains(CONSOLE_TITLE))
    };
    matches!(
        tokio::time::timeout(Duration::from_secs(3), probe).await,
        Ok(Ok(true))
    )
}

pub const CONSOLE_TITLE: &str = "<title>Fury 网页环境控制台</title>";

fn port_of(args: &[String]) -> anyhow::Result<u16> {
    Ok(args
        .iter()
        .position(|a| a == "--port")
        .and_then(|i| args.get(i + 1))
        .map(|p| p.parse())
        .transpose()?
        .unwrap_or(crate::web_console::DEFAULT_PORT))
}

/// Starts `fury-agent web console` on its own: no terminal, its own process
/// group (a launcher that exits does not take it along), output to a log.
fn spawn_console(port: u16) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let logs = crate::paths::ensure_data_dir()?.join("logs");
    std::fs::create_dir_all(&logs)?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs.join("web-console.log"))?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["web", "console", "--port", &port.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    hide_window(&mut cmd);
    cmd.spawn()?;
    Ok(())
}

fn open_in_browser(url: &str) -> anyhow::Result<()> {
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg(url);
        c
    } else if cfg!(windows) {
        // `start` hands the address to the default browser; the empty first
        // argument is the window title `start` would otherwise take it for.
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", "", url]);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    hide_window(&mut cmd);
    let status = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    anyhow::ensure!(
        status.success(),
        "could not open a browser; open {} by hand",
        url.split('#').next().unwrap_or(url)
    );
    Ok(())
}

/// `fury-agent web open [--background] [--port N]`.
pub async fn cli_open(args: &[String]) -> anyhow::Result<()> {
    let port = port_of(args)?;
    let background = args.iter().any(|a| a == "--background");
    if !console_answers(port).await {
        anyhow::ensure!(
            tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err(),
            "port {port} on 127.0.0.1 is used by another program; close it, or run `fury-agent web open --port N` with a free one"
        );
        spawn_console(port)?;
        let mut up = false;
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if console_answers(port).await {
                up = true;
                break;
            }
        }
        anyhow::ensure!(
            up,
            "the console did not start on port {port}; see {}",
            crate::paths::data_dir()
                .join("logs")
                .join("web-console.log")
                .display()
        );
    }
    if !background {
        let token = crate::web_console::token()?;
        open_in_browser(&format!("http://127.0.0.1:{port}/#token={token}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_name_maps_to_the_published_one() {
        assert_eq!(
            source_of("fury-web-relay:latest", "ghcr.io/acme", "0.8.4"),
            "ghcr.io/acme/fury-web-relay:0.8.4"
        );
        assert_eq!(
            source_of("fury-web-camoufox", "ghcr.io/acme", "1.0.0"),
            "ghcr.io/acme/fury-web-camoufox:1.0.0"
        );
        assert_eq!(
            source_of("registry.example/x/fury-web-relay:dev", "ghcr.io/acme", "1"),
            "registry.example/x/fury-web-relay:dev"
        );
    }

    #[test]
    fn pull_lines_count_layers() {
        let mut seen = std::collections::HashMap::new();
        for l in [
            "0.8.4: Pulling from acme/fury-web-relay",
            "a1b2c3d4e5f6: Pulling fs layer",
            "0f9e8d7c6b5a: Already exists",
            "a1b2c3d4e5f6: Downloading",
            "a1b2c3d4e5f6: Pull complete",
            "1234abcd5678: Waiting",
            "Digest: sha256:ffff",
            "Status: Downloaded newer image for ghcr.io/acme/fury-web-relay:0.8.4",
        ] {
            count_layer(l, &mut seen);
        }
        assert_eq!(seen.len(), 3);
        assert_eq!(seen.values().filter(|d| **d).count(), 2);
    }

    #[test]
    fn the_probe_looks_for_the_page_title() {
        assert!(crate::web_console::page_has_title(CONSOLE_TITLE));
    }
}
