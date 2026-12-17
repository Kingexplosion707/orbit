//! Orbit. One program, two roles: a small background process that stays linked
//! to your phones, and a window that exists only while it is open.
#![cfg_attr(not(test), windows_subsystem = "windows")]
#![cfg(windows)]

mod config;
mod files;
mod hub;
mod ipc;
mod iphone;
mod mirror;
mod server;
mod ui;
mod video;
mod web;
mod win;

use std::{net::TcpStream, os::windows::process::CommandExt, process::Command, time::Duration};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

fn main() {
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref().and_then(|a| a.to_str()) {
        Some("--background") => background(),
        Some("--send") => window(args.map(Into::into).collect(), None),
        Some("--page") => window(vec![], args.next().and_then(|a| a.into_string().ok())),
        _ => window(vec![], None),
    }
}

fn background() {
    if !win::claim() {
        return;
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let cfg = match config::Config::load() {
        Ok(c) => c,
        Err(e) => return log(&format!("settings: {e}")),
    };
    win::toast::register();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(4).build().expect("runtime");
    let hub = hub::Hub::new(cfg, rt.handle().clone());
    let h = hub.clone();
    std::thread::spawn(move || {
        rt.block_on(async {
            let ui = server::serve_ui(h.clone());
            let net = async {
                loop {
                    if let Err(e) = server::serve(h.clone()).await {
                        log(&format!("network: {e}"));
                    }
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            };
            h.start_iphones();
            tokio::join!(ui, net)
        })
    });
    if let Err(e) = win::run(hub) {
        log(&format!("tray: {e}"));
    }
    let _ = std::fs::remove_file(ipc::file());
}

fn log(s: &str) {
    let _ = std::fs::write(config::dir().join("last-error.txt"), s);
}

/// Reaches the background process, starting it if needed.
fn connect() -> Option<TcpStream> {
    use std::io::Write;
    for i in 0..40 {
        if let Some((port, secret)) = ipc::address() {
            if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) {
                s.write_all(secret.as_bytes()).ok()?;
                let _ = s.set_nodelay(true);
                return Some(s);
            }
        }
        if i == 0 {
            let _ = Command::new(win::exe()).arg("--background").creation_flags(0x0800_0000).spawn();
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    None
}

fn window(files: Vec<std::path::PathBuf>, page: Option<String>) {
    let Some(s) = connect() else { return };
    ui::run(s, files, page);
}
