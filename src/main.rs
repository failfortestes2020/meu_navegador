#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{sync::mpsc, time::{Duration, Instant}};
use sysinfo::{Pid, ProcessesToUpdate, System};
use tao::{
    dpi::{PhysicalPosition, PhysicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::WindowBuilder,
};
use wry::{Rect, WebViewBuilder};
use serde::Deserialize;

const SIDEBAR: u32 = 290;
const HOME: &str = "https://www.google.com";

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Command {
    Navigate { value: String },
    Back,
    Forward,
    Reload,
    Home,
    Memory,
}

fn normalize_address(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() { return HOME.into(); }
    if value.starts_with("http://") || value.starts_with("https://") {
        return value.to_owned();
    }
    if value.contains('.') && !value.contains(' ') {
        return format!("https://{value}");
    }
    format!("https://www.google.com/search?q={}", url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>())
}

fn sidebar_rect(height: u32) -> Rect {
    Rect { position: PhysicalPosition::new(0, 0).into(), size: PhysicalSize::new(SIDEBAR, height).into() }
}

fn page_rect(width: u32, height: u32) -> Rect {
    Rect {
        position: PhysicalPosition::new(SIDEBAR as i32, 0).into(),
        size: PhysicalSize::new(width.saturating_sub(SIDEBAR), height).into(),
    }
}

// Includes the browser host and its WebView2 child processes, excluding other apps.
fn browser_memory_bytes(system: &mut System) -> u64 {
    system.refresh_processes(ProcessesToUpdate::All, true);
    let root = Pid::from_u32(std::process::id());
    let processes = system.processes();
    processes.iter().filter(|(pid, _)| {
        let mut current = **pid;
        for _ in 0..64 {
            if current == root { return true; }
            match processes.get(&current).and_then(|process| process.parent()) {
                Some(parent) if parent != current => current = parent,
                _ => break,
            }
        }
        false
    }).map(|(_, process)| process.memory()).sum()
}

fn main() -> wry::Result<()> {
    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("NEXUS | Experimental Browser")
        .with_inner_size(tao::dpi::LogicalSize::new(1380.0, 860.0))
        .build(&event_loop)
        .expect("Não foi possível criar a janela");

    let size = window.inner_size();
    let (tx, rx) = mpsc::channel::<Command>();
    let mut memory_system = System::new();
    let mut last_memory_read = Instant::now() - Duration::from_secs(10);
    // A shared WebView2 user-data directory allows the shell and page to
    // reuse the same browser environment/process pool instead of isolating them.
    let data_directory = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("NexusBrowser")
        .join("WebView2");
    std::fs::create_dir_all(&data_directory)
        .expect("Não foi possível preparar o perfil WebView2");
    let _sidebar = WebViewBuilder::new()
        .with_data_directory(&data_directory)
        .with_html(include_str!("../ui/sidebar.html"))
        .with_bounds(sidebar_rect(size.height))
        .with_ipc_handler(move |message| {
            if let Ok(command) = serde_json::from_str::<Command>(message.body()) {
                let _ = tx.send(command);
            }
        })
        .build_as_child(&window)?;

    let page = WebViewBuilder::new()
        .with_data_directory(&data_directory)
        .with_url(HOME)
        .with_bounds(page_rect(size.width, size.height))
        .build_as_child(&window)?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent { event: WindowEvent::Resized(size), .. } => {
                let _ = _sidebar.set_bounds(sidebar_rect(size.height));
                let _ = page.set_bounds(page_rect(size.width, size.height));
            }
            Event::MainEventsCleared => {
                while let Ok(command) = rx.try_recv() {
                    match command {
                        Command::Navigate { value } => { let _ = page.load_url(&normalize_address(&value)); }
                        Command::Back => { let _ = page.evaluate_script("history.back()"); }
                        Command::Forward => { let _ = page.evaluate_script("history.forward()"); }
                        Command::Reload => { let _ = page.evaluate_script("location.reload()"); }
                        Command::Home => { let _ = page.load_url(HOME); }
                        Command::Memory => {
                            if last_memory_read.elapsed() >= Duration::from_secs(5) {
                                let used = browser_memory_bytes(&mut memory_system);
                                let js = format!("window.updateMemory({used})");
                                let _ = _sidebar.evaluate_script(&js);
                                last_memory_read = Instant::now();
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    });
}
