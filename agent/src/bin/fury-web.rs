// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

//! The desktop icon and login item of the web console (web/installer/README.md):
//! `fury-agent web open` from beside this program, without a terminal window.
//! On Windows a console program opened from a shortcut gets a black window for
//! as long as it runs, so this one is built for the GUI subsystem and starts
//! the agent with no window of its own. On macOS it is the executable of
//! `Fury Web.app`.
//!
//! `--background` is passed through: the login item starts the console and
//! opens no page.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::{Command, Stdio};

fn agent() -> PathBuf {
    let name = if cfg!(windows) {
        "fury-agent.exe"
    } else {
        "fury-agent"
    };
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(name)))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from(name))
}

fn hide_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = cmd;
}

fn log_path() -> PathBuf {
    fury_platform::dirs::data_dir()
        .join("logs")
        .join("web-open.log")
}

/// With no terminal there is nowhere to print, so a failure is written to a
/// log that is then opened for the operator to read.
fn show_failure(message: &str) {
    let path = log_path();
    if std::fs::write(&path, format!("Fury Web could not start:\n\n{message}\n")).is_err() {
        return;
    }
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("notepad.exe");
        c.arg(&path);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg("-e").arg(&path);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(&path);
        c
    };
    let _ = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn main() {
    let path = log_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // A file, not a pipe: the console the agent starts would inherit a pipe's
    // write end on Windows and keep it open, and reading to its end would then
    // wait for as long as the console runs.
    let log = match std::fs::File::create(&path) {
        Ok(f) => Stdio::from(f),
        Err(_) => Stdio::null(),
    };
    let mut cmd = Command::new(agent());
    // The log is read by a person in a text editor, not a terminal.
    cmd.env("NO_COLOR", "1").args(["web", "open"]);
    cmd.args(std::env::args().skip(1).filter(|a| a == "--background"));
    hide_window(&mut cmd);
    match cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .status()
    {
        Ok(status) if status.success() => {}
        Ok(_) => {
            let said = std::fs::read_to_string(&path).unwrap_or_default();
            show_failure(said.trim());
        }
        Err(e) => show_failure(&format!("cannot run {}: {e}", agent().display())),
    }
}
