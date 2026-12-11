// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

//! The console's proxy pool and environment templates (web/README.md,
//! "控制台"), each one file beside the environments.
//!
//! - `proxies.json` (0600: it holds proxy passwords): proxies kept for later,
//!   with the last check of each. Which environment uses one is not stored:
//!   it is read from the environments' own `upstream` files, so a proxy
//!   changed or an environment deleted elsewhere cannot leave it wrong.
//! - `templates.json`: the settings a batch of new environments shares.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::web::{self, CheckRecord};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolProxy {
    pub id: String,
    /// As normalise_proxy writes it, so it compares equal to an
    /// environment's `upstream`.
    pub url: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub added_at: String,
    #[serde(default)]
    pub last_check: Option<CheckRecord>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Pool {
    #[serde(default)]
    pub proxies: Vec<PoolProxy>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Template {
    pub id: String,
    pub name: String,
    /// Environments made from it are called `<prefix>-001`, `-002`, ...
    #[serde(default = "default_prefix")]
    pub prefix: String,
    #[serde(default)]
    pub engine: Option<String>,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub canvas: Option<String>,
    #[serde(default = "yes")]
    pub ip_lock: bool,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub start_urls: Vec<String>,
    #[serde(default)]
    pub notes: String,
}

fn default_prefix() -> String {
    "env".into()
}

fn yes() -> bool {
    true
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Templates {
    #[serde(default)]
    templates: Vec<Template>,
}

fn pool_path() -> anyhow::Result<PathBuf> {
    Ok(web::web_dir()?.join("proxies.json"))
}

fn templates_path() -> anyhow::Result<PathBuf> {
    Ok(web::web_dir()?.join("templates.json"))
}

fn read_json<T: Default + serde::de::DeserializeOwned>(path: &PathBuf) -> anyhow::Result<T> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(serde_json::from_str(&s)
            .map_err(|e| anyhow::anyhow!("{} is not readable: {e}", path.display()))?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.into()),
    }
}

/// Through a temporary file, as meta.json is: a crash mid-write keeps the
/// old file whole.
fn write_json<T: Serialize>(path: &PathBuf, value: &T) -> anyhow::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("no directory"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension("json.tmp");
    web::write_secret(&tmp, &serde_json::to_string_pretty(value)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn read_pool() -> anyhow::Result<Pool> {
    read_json(&pool_path()?)
}

pub fn write_pool(pool: &Pool) -> anyhow::Result<()> {
    write_json(&pool_path()?, pool)
}

pub fn read_templates() -> anyhow::Result<Vec<Template>> {
    Ok(read_json::<Templates>(&templates_path()?)?.templates)
}

pub fn write_templates(templates: Vec<Template>) -> anyhow::Result<()> {
    write_json(&templates_path()?, &Templates { templates })
}

/// Proxy URL → the environments whose `upstream` it is.
pub fn assignments() -> anyhow::Result<HashMap<String, Vec<String>>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for name in web::names()? {
        if let Ok(Some(url)) = web::read_proxy(&name) {
            map.entry(url).or_default().push(name);
        }
    }
    Ok(map)
}

#[derive(Debug, Serialize)]
pub struct Added {
    pub added: usize,
    pub duplicates: Vec<usize>,
    pub errors: Vec<LineError>,
}

#[derive(Debug, Serialize)]
pub struct LineError {
    pub line: usize,
    pub text: String,
    pub error: String,
}

/// One proxy per line, in any shape the import dialog reads; `----` and what
/// follows it (a login on an import line) is left out. A proxy already in the
/// pool, or twice in the block, is counted, not added.
pub fn add_lines(
    pool: &mut Pool,
    text: &str,
    label: &str,
    tags: &[String],
    default_scheme: Option<&str>,
) -> Added {
    let mut out = Added {
        added: 0,
        duplicates: Vec::new(),
        errors: Vec::new(),
    };
    let default_scheme = default_scheme
        .map(str::trim)
        .filter(|s| matches!(*s, "http" | "https" | "socks5"));
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split("----").next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let has_explicit_scheme = line.contains("://")
            || line
                .split_once([' ', '\t', ':'])
                .is_some_and(|(head, _)| {
                    matches!(
                        head.to_ascii_lowercase().as_str(),
                        "http" | "https" | "socks5" | "socks5h" | "socks" | "wireguard" | "mihomo"
                    )
                });
        let normalised = web::normalise_proxy(line).map(|url| {
            if !has_explicit_scheme {
                if let Some(scheme) = default_scheme {
                    return web::with_scheme(&url, scheme);
                }
            }
            url
        });
        match normalised {
            Ok(url) => {
                if pool.proxies.iter().any(|p| p.url == url) {
                    out.duplicates.push(i + 1);
                    continue;
                }
                pool.proxies.push(PoolProxy {
                    id: uuid::Uuid::now_v7().to_string(),
                    url,
                    label: label.to_string(),
                    tags: tags.to_vec(),
                    added_at: web::now_rfc3339(),
                    last_check: None,
                });
                out.added += 1;
            }
            Err(e) => out.errors.push(LineError {
                line: i + 1,
                text: line.chars().take(60).collect(),
                error: format!("{e:#}"),
            }),
        }
    }
    out
}

/// A template as the console sent it, held to what create_env accepts.
pub fn validate(t: &Template) -> anyhow::Result<()> {
    anyhow::ensure!(!t.name.trim().is_empty(), "a template needs a name");
    web::ensure_name(&format!("{}-001", t.prefix)).map_err(|_| {
        anyhow::anyhow!("prefix: a-z, 0-9 and '-', not starting with '-', up to 36 characters")
    })?;
    if let Some(os) = &t.os {
        anyhow::ensure!(
            web::OSES.contains(&os.as_str()),
            "os: one of {}",
            web::OSES.join(", ")
        );
    }
    let engine = t.engine.as_deref().unwrap_or(web::DEFAULT_ENGINE);
    anyhow::ensure!(
        web::ENGINES.contains(&engine),
        "engine: one of {}",
        web::ENGINES.join(", ")
    );
    if let Some(c) = &t.canvas {
        let modes = web::canvas_modes(engine);
        anyhow::ensure!(
            modes.contains(&c.as_str()),
            "canvas: one of {}",
            modes.join(", ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_join_the_pool_once() {
        let mut pool = Pool::default();
        let r = add_lines(
            &mut pool,
            "# c\n1.2.3.4:8000:u:p\nbad\n1.2.3.4:8000:u:p----alice----pw\nsocks5://u:p@5.6.7.8:1080\n",
            "us",
            &["a".into()],
            None,
        );
        assert_eq!(r.added, 2);
        assert_eq!(r.duplicates, vec![4]);
        assert_eq!(r.errors.len(), 1);
        assert_eq!(r.errors[0].line, 3);
        assert_eq!(pool.proxies[0].url, "http://u:p@1.2.3.4:8000");
        assert_eq!(pool.proxies[0].label, "us");
        let again = add_lines(&mut pool, "1.2.3.4:8000:u:p", "", &[], None);
        assert_eq!(again.added, 0);
        assert_eq!(again.duplicates, vec![1]);
        let r2 = add_lines(
            &mut pool,
            "9.9.9.9:5555:u:p\nhttp://u:p@8.8.8.8:8080\n",
            "",
            &[],
            Some("socks5"),
        );
        assert_eq!(r2.added, 2);
        assert_eq!(pool.proxies[2].url, "socks5://u:p@9.9.9.9:5555");
        assert_eq!(pool.proxies[3].url, "http://u:p@8.8.8.8:8080");
    }

    #[test]
    fn templates_are_held_to_what_creation_accepts() {
        let t = |prefix: &str, os: Option<&str>| Template {
            id: "x".into(),
            name: "t".into(),
            prefix: prefix.into(),
            engine: None,
            os: os.map(str::to_string),
            canvas: None,
            ip_lock: true,
            group: String::new(),
            tags: vec![],
            start_urls: vec![],
            notes: String::new(),
        };
        assert!(validate(&t("shop", Some("macos"))).is_ok());
        assert!(validate(&t("Shop", None)).is_err());
        assert!(validate(&t("-x", None)).is_err());
        assert!(validate(&t("shop", Some("android"))).is_err());
        let chrome = |canvas: &str| Template {
            engine: Some("chromium".into()),
            canvas: Some(canvas.into()),
            ..t("shop", Some("windows"))
        };
        assert!(validate(&chrome("seed")).is_ok());
        assert!(validate(&chrome("random")).is_err());
        assert!(validate(&Template { engine: Some("webkit".into()), ..t("shop", None) }).is_err());
        let old: Template = serde_json::from_str(r#"{"id":"1","name":"n"}"#).unwrap();
        assert_eq!(old.prefix, "env");
        assert!(old.ip_lock);
    }
}
