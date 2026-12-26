#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{sync::mpsc, thread, time::{Duration, Instant}};
use sysinfo::{Pid, ProcessesToUpdate, System};
use tao::{
    dpi::{PhysicalPosition, PhysicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};
use wry::{Rect, WebViewBuilder};
use serde::Deserialize;
#[cfg(target_os = "windows")]
use tao::platform::windows::WindowExtWindows;

const SIDEBAR: u32 = 290;
const COLLAPSED: u32 = 0;
const FLOAT_SIZE: u32 = 48;
const ANIMATION_MS: f32 = 420.0;
const HOME: &str = "https://www.google.com";
const AD_BLOCK_SCRIPT: &str = r#"
(() => {
 if (window.__todioxAdBlockInstalled) return;
 window.__todioxAdBlockInstalled = true;
 const domains = ['doubleclick.net','googlesyndication.com','googleadservices.com','adnxs.com','adsrvr.org','taboola.com','outbrain.com','criteo.com','pubmatic.com','rubiconproject.com','openx.net'];
 const blocked = url => { try { const h = new URL(String(url), location.href).hostname.toLowerCase(); return domains.some(d => h === d || h.endsWith('.'+d)); } catch { return false; } };
 let enabled = false;
 let tabId = 0;
 const report = url => { try { window.ipc.postMessage(JSON.stringify({type:"ad_blocked",id:tabId,domain:new URL(String(url),location.href).hostname})); } catch {} };
 const css = '[id^="google_ads_"],[id^="div-gpt-ad"],.adsbygoogle,[data-ad-slot],.ad-container,.advertisement,iframe[src*="doubleclick.net"]{display:none!important}';
 let style;
 const apply = () => {
   if (!document.documentElement) return;
   if (enabled && !style) { style = document.createElement('style'); style.textContent = css; document.documentElement.appendChild(style); }
   if (!enabled && style) { style.remove(); style = null; }
 };
 document.addEventListener('DOMContentLoaded', apply);
 const fetchOriginal = window.fetch;
 window.fetch = function(resource) {
   const url = typeof resource === 'string' ? resource : resource && resource.url;
   if (enabled && blocked(url)) { report(url); return Promise.reject(new TypeError('Blocked by TODIOX')); }
   return fetchOriginal.apply(this, arguments);
 };
 const xhrOpen = XMLHttpRequest.prototype.open, xhrSend = XMLHttpRequest.prototype.send;
 XMLHttpRequest.prototype.open = function(method, url) { this.__todioxBlocked = blocked(url); this.__todioxUrl = url; return xhrOpen.apply(this, arguments); };
 XMLHttpRequest.prototype.send = function() { if (enabled && this.__todioxBlocked) { report(this.responseURL || this.__todioxUrl); this.abort(); return; } return xhrSend.apply(this, arguments); };
 window.__todioxSetAdBlock = value => { enabled = !!value; apply(); };
 window.__todioxSetTabId = value => { tabId = Number(value) || 0; };
 document.addEventListener("keydown", e => { if (e.ctrlKey && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "r") { e.preventDefault(); window.ipc.postMessage(JSON.stringify({type:"reload_fresh"})); } }, true);
})();
"#;
fn ad_block_command(enabled: bool) -> String {
    format!("window.__todioxSetAdBlock && window.__todioxSetAdBlock({enabled});")
}


#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Command {
    Navigate { value: String },
    Back,
    Forward,
    Reload,
    Home,
    ToggleSidebar,
    MoveFloat { dx: i32, dy: i32 },
    NewTab { value: Option<String> },
    SwitchTab { id: u64 },
    CloseTab { id: u64 },
    SuspendTab { id: u64 },
    SetEcoMode { enabled: bool },
    SetAdBlock { enabled: bool },
    AdBlocked { id: u64, domain: String },
    ReloadFresh,
    TabNavigated { id: u64, url: String },
    TabLoaded { id: u64, url: String },
}

// Reorder the existing launcher HWND, without creating a WebView inside Tao's callback.
#[cfg(target_os = "windows")]
fn raise_overlay(window: &tao::window::Window, target_width: i32, target_height: Option<i32>) {
    use std::ffi::c_void;
    type Hwnd = *mut c_void;
    #[repr(C)]
    struct WinRect { left: i32, top: i32, right: i32, bottom: i32 }
    #[link(name = "user32")]
    extern "system" {
        fn EnumChildWindows(parent: Hwnd, callback: unsafe extern "system" fn(Hwnd, isize) -> i32, param: isize) -> i32;
        fn GetWindowRect(hwnd: Hwnd, rect: *mut WinRect) -> i32;
        fn GetParent(hwnd: Hwnd) -> Hwnd;
        fn SetWindowPos(hwnd: Hwnd, after: Hwnd, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    }
    struct Search { root: Hwnd, found: Hwnd, width: i32, height: Option<i32> }
    unsafe extern "system" fn visit(hwnd: Hwnd, context: isize) -> i32 {
        let search = &mut *(context as *mut Search);
        let mut rect = WinRect { left: 0, top: 0, right: 0, bottom: 0 };
        if GetWindowRect(hwnd, &mut rect) == 0 { return 1; }
        // Direct child only: the browser renderer may contain nested HWNDs.
        if GetParent(hwnd) != search.root { return 1; }
        if rect.right - rect.left == search.width && search.height.map_or(true, |height| rect.bottom - rect.top == height) {
            search.found = hwnd;
            return 0;
        }
        1
    }
    let mut search = Search { root: window.hwnd() as Hwnd, found: std::ptr::null_mut(), width: target_width, height: target_height };
    unsafe {
        EnumChildWindows(search.root, visit, &mut search as *mut Search as isize);
        if !search.found.is_null() {
            // HWND_TOP = null; SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE.
            SetWindowPos(search.found, std::ptr::null_mut(), 0, 0, 0, 0, 0x0002 | 0x0001 | 0x0010);
        }
    }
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

fn page_rect(width: u32, height: u32, sidebar_width: u32) -> Rect {
    Rect {
        position: PhysicalPosition::new(sidebar_width as i32, 0).into(),
        size: PhysicalSize::new(width.saturating_sub(sidebar_width), height).into(),
    }
}


// Windows private commit: unlike summed working sets, shared physical pages are
// not charged to every process. This is committed private memory, not physical RAM.
#[cfg(target_os = "windows")]
fn private_commit_bytes(pid: u32) -> Option<u64> {
    use std::ffi::c_void;
    type Handle = *mut c_void;
    #[repr(C)]
    struct Counters {
        cb: u32, page_fault_count: u32, peak_working_set_size: usize,
        working_set_size: usize, quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize, quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize, pagefile_usage: usize,
        peak_pagefile_usage: usize, private_usage: usize,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
    }
    #[link(name = "psapi")]
    extern "system" {
        fn GetProcessMemoryInfo(process: Handle, counters: *mut Counters, size: u32) -> i32;
    }
    unsafe {
        let handle = OpenProcess(0x1000 | 0x0400, 0, pid);
        if handle.is_null() { return None; }
        let mut counters: Counters = std::mem::zeroed();
        counters.cb = std::mem::size_of::<Counters>() as u32;
        let ok = GetProcessMemoryInfo(handle, &mut counters, counters.cb);
        CloseHandle(handle);
        if ok == 0 { None } else { Some(counters.private_usage as u64) }
    }
}

// Resident memory (RSS/working set) is NOT private memory: shared pages can
// be counted in multiple processes. Keep this explicit in the UI.
#[derive(Clone, Copy)]
struct MemorySample {
    resident_bytes: u64,
    process_count: usize,
    host_bytes: u64,
    private_bytes: Option<u64>,
    gpu_process_bytes: u64,
    renderer_process_bytes: u64,
}

fn browser_memory_sample(system: &mut System) -> MemorySample {
    system.refresh_processes(ProcessesToUpdate::All, true);
    let root = Pid::from_u32(std::process::id());
    let processes = system.processes();
    let descendants: Vec<_> = processes.iter().filter(|(pid, _)| {
        let mut current = **pid;
        for _ in 0..64 {
            if current == root { return true; }
            match processes.get(&current).and_then(|process| process.parent()) {
                Some(parent) if parent != current => current = parent,
                _ => break,
            }
        }
        false
    }).collect();
    MemorySample {
        resident_bytes: descendants.iter().map(|(_, process)| process.memory()).sum(),
        process_count: descendants.len(),
        host_bytes: processes.get(&root).map(|process| process.memory()).unwrap_or(0),
        gpu_process_bytes: descendants.iter().filter(|(_, process)| process.cmd().iter().any(|arg| arg.to_string_lossy().contains("--type=gpu-process"))).map(|(_, process)| process.memory()).sum(),
        renderer_process_bytes: descendants.iter().filter(|(_, process)| process.cmd().iter().any(|arg| arg.to_string_lossy().contains("--type=renderer"))).map(|(_, process)| process.memory()).sum(),
        private_bytes: {
            #[cfg(target_os = "windows")]
            { let values: Vec<_> = descendants.iter().map(|(pid, _)| private_commit_bytes(pid.as_u32())).collect();
              if values.iter().all(Option::is_some) { Some(values.into_iter().flatten().sum()) } else { None } }
            #[cfg(not(target_os = "windows"))]
            { None }
        },
    }
}

struct BrowserTab {
    id: u64,
    url: String,
    view: wry::WebView,
    loading: bool,
    last_active: Instant,
    suspended: bool,
}

fn sync_tabs(sidebar: &wry::WebView, tabs: &[BrowserTab], active: u64) {
    let items: Vec<_> = tabs.iter().map(|tab| {
        serde_json::json!({"id": tab.id, "url": tab.url, "loading": tab.loading, "inactive_seconds": if tab.id == active { 0 } else { tab.last_active.elapsed().as_secs() }, "suspended": tab.suspended})
    }).collect();
    let payload = serde_json::json!({"tabs": items, "active": active});
    let script = format!("window.renderTabs({payload})");
    let _ = sidebar.evaluate_script(&script);
}

fn build_floating(window: &tao::window::Window, tx: mpsc::Sender<Command>, proxy: tao::event_loop::EventLoopProxy<()>, x: i32, y: i32) -> wry::Result<wry::WebView> {
    WebViewBuilder::new()
        .with_html(include_str!("../ui/floating.html"))
        .with_transparent(true)
        .with_bounds(Rect { position: PhysicalPosition::new(x, y).into(), size: PhysicalSize::new(FLOAT_SIZE, FLOAT_SIZE).into() })
        .with_ipc_handler(move |message| {
            if let Ok(command) = serde_json::from_str::<Command>(message.body()) {
                if tx.send(command).is_ok() { let _ = proxy.send_event(()); }
            }
        })
        .build_as_child(window)
}

fn main() -> wry::Result<()> {
    let event_loop = EventLoopBuilder::<()>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_title("TODIOX | Browser")
        .with_inner_size(tao::dpi::LogicalSize::new(1380.0, 860.0))
        .build(&event_loop)
        .expect("Não foi possível criar a janela");

    let size = window.inner_size();
    let (tx, rx) = mpsc::channel::<Command>();
    let wake_proxy = event_loop.create_proxy();
    // Sample memory outside the UI thread: process enumeration can block clicks.
    let (memory_tx, memory_rx) = mpsc::channel::<MemorySample>();
    let memory_proxy = event_loop.create_proxy();
    thread::spawn(move || {
        let mut system = System::new();
        loop {
            let used = browser_memory_sample(&mut system);
            if memory_tx.send(used).is_err() { break; }
            let _ = memory_proxy.send_event(());
            thread::sleep(Duration::from_secs(5));
        }
    });
    let navigation_tx = tx.clone();
    let navigation_proxy = wake_proxy.clone();
    let first_navigation_tx = navigation_tx.clone();
    let first_navigation_proxy = navigation_proxy.clone();
    let first_loaded_tx = navigation_tx.clone();
    let first_loaded_proxy = navigation_proxy.clone();
    let page = WebViewBuilder::new()
        .with_initialization_script(AD_BLOCK_SCRIPT)
        .with_ipc_handler({ let tx = navigation_tx.clone(); let proxy = navigation_proxy.clone(); move |message| { if let Ok(command) = serde_json::from_str::<Command>(message.body()) { if tx.send(command).is_ok() { let _ = proxy.send_event(()); } } } })
        .with_on_page_load_handler(move |event, url| {
            if matches!(event, wry::PageLoadEvent::Finished) {
                if first_loaded_tx.send(Command::TabLoaded { id: 1, url }).is_ok() {
                    let _ = first_loaded_proxy.send_event(());
                }
            }
        })
        .with_navigation_handler(move |url| {
            if first_navigation_tx.send(Command::TabNavigated { id: 1, url }).is_ok() {
                let _ = first_navigation_proxy.send_event(());
            }
            true
        })
        .with_url(HOME)
        .with_bounds(page_rect(size.width, size.height, 0))
        .build_as_child(&window)?;

    let _sidebar = WebViewBuilder::new()
        .with_html(include_str!("../ui/sidebar.html"))
        .with_bounds(Rect { position: PhysicalPosition::new(-(SIDEBAR as i32), 0).into(), size: PhysicalSize::new(SIDEBAR, size.height).into() })
        .with_ipc_handler(move |message| {
            if let Ok(command) = serde_json::from_str::<Command>(message.body()) {
                if tx.send(command).is_ok() { let _ = wake_proxy.send_event(()); }
            }
        })
        .build_as_child(&window)?;
    let _ = _sidebar.set_visible(false);

    // The launcher is created last so it overlays all page child windows.
    let floating = build_floating(&window, navigation_tx.clone(), navigation_proxy.clone(), 10, 12)?;
    let mut float_x: i32 = 10;
    let mut float_y: i32 = 12;
    let mut tabs = vec![BrowserTab {
        id: 1, url: HOME.to_string(), view: page, loading: true,
        last_active: Instant::now(), suspended: false,
    }];
    let mut active = 1u64;
    let _ = tabs[0].view.evaluate_script("window.__todioxSetTabId && window.__todioxSetTabId(1)");
    let mut next_id = 2u64;
    let mut tab_sync_pending = true;
    let mut sidebar_width = COLLAPSED;
    let mut sidebar_open = false;
    let mut eco_mode = false;
    let mut ad_block_enabled = false;
    let mut blocked_total: u64 = 0;
    let mut blocked_domains: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    let mut last_eco_check = Instant::now();
    let mut sidebar_animation: Option<(Instant, u32, u32)> = None;
    let mut launcher_raise_at: Option<Instant> = Some(Instant::now() + Duration::from_millis(200));

    event_loop.run(move |event, _, control_flow| {
        *control_flow = if sidebar_animation.is_some() { ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(16)) } else if let Some(deadline) = launcher_raise_at { ControlFlow::WaitUntil(deadline) } else if eco_mode { ControlFlow::WaitUntil(last_eco_check + Duration::from_secs(30)) } else { ControlFlow::Wait };
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent { event: WindowEvent::Resized(size), .. } => {
                let _ = _sidebar.set_bounds(Rect { position: PhysicalPosition::new(sidebar_width as i32 - SIDEBAR as i32, 0).into(), size: PhysicalSize::new(SIDEBAR, size.height).into() });
                float_x = float_x.clamp(0, size.width.saturating_sub(FLOAT_SIZE) as i32);
                float_y = float_y.clamp(0, size.height.saturating_sub(FLOAT_SIZE) as i32);
                let _ = floating.set_bounds(Rect { position: PhysicalPosition::new(float_x, float_y).into(), size: PhysicalSize::new(FLOAT_SIZE, FLOAT_SIZE).into() });
                for tab in &tabs { let _ = tab.view.set_bounds(page_rect(size.width, size.height, 0)); }
            }
            Event::MainEventsCleared => {
                if launcher_raise_at.is_some_and(|deadline| Instant::now() >= deadline) {
                    launcher_raise_at = None;
                    #[cfg(target_os = "windows")]
                    if sidebar_open { raise_overlay(&window, SIDEBAR as i32, Some(window.inner_size().height as i32)); }
                    raise_overlay(&window, FLOAT_SIZE as i32, Some(FLOAT_SIZE as i32));
                }
                if let Some((started, from, to)) = sidebar_animation {
                    let progress = (started.elapsed().as_secs_f32() * 1000.0 / ANIMATION_MS).min(1.0);
                    let eased = if progress < 0.5 { 4.0 * progress * progress * progress } else { 1.0 - (-2.0 * progress + 2.0).powi(3) / 2.0 };
                    let width = (from as f32 + (to as f32 - from as f32) * eased).round() as u32;
                    if width != sidebar_width {
                        sidebar_width = width;
                        let size = window.inner_size();
                        let _ = _sidebar.set_bounds(Rect { position: PhysicalPosition::new(sidebar_width as i32 - SIDEBAR as i32, 0).into(), size: PhysicalSize::new(SIDEBAR, size.height).into() });
                        if sidebar_open {
                            #[cfg(target_os = "windows")]
                            raise_overlay(&window, SIDEBAR as i32, Some(size.height as i32));
                        }
                    }
                    if progress >= 1.0 { sidebar_animation = None; if !sidebar_open { let _ = _sidebar.set_visible(false); } }
                }
                // Eco mode is opt-in. Suspend inactive pages after 10 minutes; never suspend the active tab.
                if eco_mode && last_eco_check.elapsed() >= Duration::from_secs(30) {
                    last_eco_check = Instant::now();
                    for tab in &mut tabs {
                        if tab.id != active && !tab.suspended && tab.last_active.elapsed() >= Duration::from_secs(600) {
                            if tab.view.load_url("about:blank").is_ok() { tab.suspended = true; tab.loading = false; tab_sync_pending = true; }
                        }
                    }
                }
                // Only the newest sample matters; never block navigation on RAM scanning.
                let mut latest_memory = None;
                while let Ok(value) = memory_rx.try_recv() { latest_memory = Some(value); }
                if let Some(used) = latest_memory {
                    let payload = serde_json::json!({
                        "resident": used.resident_bytes,
                        "host": used.host_bytes,
                        "private": used.private_bytes,
                        "gpu": used.gpu_process_bytes,
                        "renderers": used.renderer_process_bytes,
                        "processes": used.process_count
                    });
                    let _ = _sidebar.evaluate_script(&format!("window.updateMemory({payload})"));
                }
                while let Ok(command) = rx.try_recv() {
                    match command {
                        Command::ToggleSidebar => {
                            sidebar_open = !sidebar_open;
                            if sidebar_open {
                                let _ = _sidebar.set_visible(true);
                                #[cfg(target_os = "windows")]
                                raise_overlay(&window, SIDEBAR as i32, Some(window.inner_size().height as i32));
                            }
                            sidebar_animation = Some((Instant::now(), sidebar_width, if sidebar_open { SIDEBAR } else { COLLAPSED }));
                            let _ = _sidebar.evaluate_script(&format!("window.setSidebarOpen({})", sidebar_open));
                        }
                        Command::MoveFloat { dx, dy } => {
                            let size = window.inner_size();
                            float_x = (float_x.saturating_add(dx)).clamp(0, size.width.saturating_sub(FLOAT_SIZE) as i32);
                            float_y = (float_y.saturating_add(dy)).clamp(0, size.height.saturating_sub(FLOAT_SIZE) as i32);
                            let _ = floating.set_bounds(Rect { position: PhysicalPosition::new(float_x, float_y).into(), size: PhysicalSize::new(FLOAT_SIZE, FLOAT_SIZE).into() });
                        }
                        Command::Navigate { value } => {
                            let address = normalize_address(&value);
                            if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == active) {
                                if tab.view.load_url(&address).is_ok() {
                                    tab.url = address;
                                    tab.loading = true;
                                    tab_sync_pending = true;
                                }
                            }
                        }
                        Command::Back => {
                            if let Some(tab) = tabs.iter().find(|tab| tab.id == active) {
                                let _ = tab.view.evaluate_script("history.back()");
                            }
                        }
                        Command::Forward => {
                            if let Some(tab) = tabs.iter().find(|tab| tab.id == active) {
                                let _ = tab.view.evaluate_script("history.forward()");
                            }
                        }
                        Command::Reload => {
                            if let Some(tab) = tabs.iter().find(|tab| tab.id == active) {
                                let _ = tab.view.evaluate_script("location.reload()");
                            }
                        }
                        Command::Home => {
                            if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == active) {
                                if tab.view.load_url(HOME).is_ok() {
                                    tab.url = HOME.into();
                                    tab.loading = true;
                                    tab_sync_pending = true;
                                }
                            }
                        }
                        Command::NewTab { value } => {
                            let address = value.as_deref().map(normalize_address).unwrap_or_else(|| HOME.into());
                            let id = next_id;
                            let tab_tx = navigation_tx.clone();
                            let tab_proxy = navigation_proxy.clone();
                            let loaded_tx = navigation_tx.clone();
                            let loaded_proxy = navigation_proxy.clone();
                            match WebViewBuilder::new()
                                .with_initialization_script(AD_BLOCK_SCRIPT)
                                .with_ipc_handler({ let tx = navigation_tx.clone(); let proxy = navigation_proxy.clone(); move |message| { if let Ok(command) = serde_json::from_str::<Command>(message.body()) { if tx.send(command).is_ok() { let _ = proxy.send_event(()); } } } })
                                .with_on_page_load_handler(move |event, url| {
                                    if matches!(event, wry::PageLoadEvent::Finished) {
                                        if loaded_tx.send(Command::TabLoaded { id, url }).is_ok() {
                                            let _ = loaded_proxy.send_event(());
                                        }
                                    }
                                })
                                .with_navigation_handler(move |url| {
                                    if tab_tx.send(Command::TabNavigated { id, url }).is_ok() {
                                        let _ = tab_proxy.send_event(());
                                    }
                                    true
                                })
                                .with_url(&address)
                                .with_bounds(page_rect(window.inner_size().width, window.inner_size().height, 0))
                                .build_as_child(&window)
                            {
                                Ok(view) => {
                                    for old in &tabs { let _ = old.view.set_visible(false); }
                                    next_id += 1;
                                    let _ = view.evaluate_script(&format!("window.__todioxSetTabId && window.__todioxSetTabId({id})"));
                                    if ad_block_enabled { let _ = view.evaluate_script(&ad_block_command(true)); }
                                    tabs.push(BrowserTab { id, url: address, view, loading: true, last_active: Instant::now(), suspended: false });
                                    active = id;
                                    launcher_raise_at = Some(Instant::now() + Duration::from_millis(180));
                                    tab_sync_pending = true;
                                }
                                Err(err) => eprintln!("Erro ao criar aba: {err}"),
                            }
                        }
                        Command::SwitchTab { id } => {
                            if tabs.iter().any(|tab| tab.id == id) {
                                for tab in &tabs {
                                    let _ = tab.view.set_visible(tab.id == id);
                                }
                                active = id;
                                if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) {
                                    if tab.suspended { tab.suspended = false; let _ = tab.view.load_url(&tab.url); tab.loading = true; }
                                }
                                launcher_raise_at = Some(Instant::now() + Duration::from_millis(120));
                                if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) { tab.last_active = Instant::now(); }
                                tab_sync_pending = true;
                            }
                        }
                        Command::AdBlocked { id: _, domain } => {
                            if ad_block_enabled && domain.len() <= 253 {
                                blocked_total += 1;
                                *blocked_domains.entry(domain).or_default() += 1;
                                let top: Vec<_> = blocked_domains.iter().map(|(host, count)| (host.clone(), *count)).collect();
                                let payload = serde_json::json!({"total": blocked_total, "domains": top});
                                let _ = _sidebar.evaluate_script(&format!("window.updateAdStats({payload})"));
                            }
                        }
                        Command::ReloadFresh => {
                            if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == active) {
                                if let Ok(mut url) = url::Url::parse(&tab.url) {
                                    if url.scheme() == "https" || url.scheme() == "http" {
                                        url.query_pairs_mut().append_pair("_todiox_refresh", &format!("{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()));
                                        let _ = tab.view.load_url(url.as_str());
                                    } else { let _ = tab.view.evaluate_script("location.reload()"); }
                                }
                            }
                        }
                        Command::SetAdBlock { enabled } => {
                            ad_block_enabled = enabled;
                            for tab in &tabs { let _ = tab.view.evaluate_script(&ad_block_command(enabled)); }
                            let _ = _sidebar.evaluate_script(&format!("window.setAdBlock({enabled})"));
                        }
                        Command::SetEcoMode { enabled } => {
                            eco_mode = enabled;
                            let _ = _sidebar.evaluate_script(&format!("window.setEcoMode({enabled})"));
                        }
                        Command::SuspendTab { id } => {
                            if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id && tab.id != active && !tab.suspended) {
                                if tab.view.load_url("about:blank").is_ok() { tab.suspended = true; tab.loading = false; tab_sync_pending = true; }
                            }
                        }
                        Command::CloseTab { id } => {
                            if tabs.len() > 1 {
                                if let Some(index) = tabs.iter().position(|tab| tab.id == id) {
                                    let closed = tabs.remove(index);
                                    drop(closed);
                                    if active == id {
                                        active = tabs[index.saturating_sub(1).min(tabs.len() - 1)].id;
                                    }
                                    for tab in &mut tabs {
                                        let _ = tab.view.set_visible(tab.id == active);
                                        if tab.id == active && tab.suspended { tab.suspended = false; let _ = tab.view.load_url(&tab.url); tab.loading = true; }
                                    }
                                    tab_sync_pending = true;
                                }
                            }
                        }
                        Command::TabNavigated { id, url } => {
                            if id == active { launcher_raise_at = Some(Instant::now() + Duration::from_millis(160)); }
                            if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) {
                                if tab.suspended { continue; }
                                if tab.url != url || !tab.loading {
                                    tab.url = url;
                                    tab.loading = true;
                                    tab_sync_pending = true;
                                }
                            }
                        }
                        Command::TabLoaded { id, url } => {
                            if let Some(tab) = tabs.iter().find(|tab| tab.id == id) { let _ = tab.view.evaluate_script(&format!("window.__todioxSetTabId && window.__todioxSetTabId({id})")); if ad_block_enabled { let _ = tab.view.evaluate_script(&ad_block_command(true)); } }
                            if id == active { launcher_raise_at = Some(Instant::now() + Duration::from_millis(160)); }
                            if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) {
                                if tab.suspended { continue; }
                                if tab.url != url || tab.loading {
                                    tab.url = url;
                                    tab.loading = false;
                                    tab_sync_pending = true;
                                }
                            }
                        }
                    }
                }
                if tab_sync_pending {
                    sync_tabs(&_sidebar, &tabs, active);
                    tab_sync_pending = false;
                }
            }
            _ => {}
        }
    });
}
