// Linux X11 AT-SPI2 + EWMH backend — Phase 1 stub (full impl in Phase 3).
// Mirrors Windows engine public API so agent/harness stay platform-agnostic.
use crate::types::{BrowserTab, Rect, UiAction, UiNode, UiSnapshot, WindowInfo};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::sync::mpsc;
use std::time::Duration;
use tokio::sync::oneshot;
#[cfg(target_os = "linux")]
use x11rb::connection::Connection;

#[derive(Debug, Clone)]
pub struct UiaActionResult {
    pub success: bool,
    pub message: String,
    pub snapshot: Option<UiSnapshot>,
}

#[derive(Clone)]
pub struct UiaEngine {
    tx: mpsc::Sender<UiaCommand>,
}

enum UiaCommand {
    SnapshotForeground { max_nodes: usize, browser_tabs: bool, reply: oneshot::Sender<Result<UiSnapshot>> },
    SnapshotWindow { hwnd: isize, max_nodes: usize, reply: oneshot::Sender<Result<UiSnapshot>> },
    ListWindows { reply: oneshot::Sender<Result<Vec<WindowInfo>>> },
    ListBrowserTabs { reply: oneshot::Sender<Result<Vec<BrowserTab>>> },
    ActivateTab { hwnd: isize, title: String, reply: oneshot::Sender<Result<String>> },
    Invoke { id: String, name: Option<String>, reply: oneshot::Sender<Result<UiaActionResult>> },
    SetValue { id: String, value: String, reply: oneshot::Sender<Result<UiaActionResult>> },
    Toggle { id: String, reply: oneshot::Sender<Result<UiaActionResult>> },
    Select { id: String, reply: oneshot::Sender<Result<UiaActionResult>> },
    Expand { id: String, expand: bool, reply: oneshot::Sender<Result<UiaActionResult>> },
    Focus { id: String, reply: oneshot::Sender<Result<UiaActionResult>> },
    Scroll { id: String, direction: String, amount: i32, reply: oneshot::Sender<Result<UiaActionResult>> },
    QueryFocused { reply: oneshot::Sender<Result<Option<UiNode>>> },
    QueryControls { query: String, reply: oneshot::Sender<Result<Vec<UiNode>>> },
    QueryRegion { left: i32, top: i32, right: i32, bottom: i32, reply: oneshot::Sender<Result<Vec<UiNode>>> },
    ExpandSubtree { id: String, reply: oneshot::Sender<Result<Vec<UiNode>>> },
    ReadTextRows { reply: oneshot::Sender<Result<Vec<String>>> },
}

impl UiaEngine {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel::<UiaCommand>();
        std::thread::Builder::new().name("buadive-uia-linux".into()).spawn(move || {
            // Phase 1: simple loop that returns empty/synthetic snapshots.
            // Phase 3 will own zbus::Connection + x11rb::Connection here.
            for cmd in rx {
                match cmd {
                    UiaCommand::SnapshotForeground { reply, .. } => {
                        let snap = synthetic_foreground_snapshot();
                        let _ = reply.send(Ok(snap));
                    }
                    UiaCommand::SnapshotWindow { hwnd, reply, .. } => {
                        let mut snap = synthetic_foreground_snapshot();
                        snap.window.hwnd = hwnd;
                        let _ = reply.send(Ok(snap));
                    }
                    UiaCommand::ListWindows { reply } => {
                        let windows = x11_list_windows().unwrap_or_default();
                        let _ = reply.send(Ok(windows));
                    }
                    UiaCommand::ListBrowserTabs { reply } => {
                        let _ = reply.send(Ok(Vec::new()));
                    }
                    UiaCommand::ActivateTab { reply, .. } => { let _ = reply.send(Err(anyhow!("AT-SPI tab activation not yet implemented"))); }
                    UiaCommand::Invoke { reply, .. } => { let _ = reply.send(Ok(UiaActionResult { success: false, message: "Invoke not yet implemented on Linux (AT-SPI)".into(), snapshot: None })); }
                    UiaCommand::SetValue { reply, .. } => { let _ = reply.send(Ok(UiaActionResult { success: false, message: "SetValue not yet implemented on Linux".into(), snapshot: None })); }
                    UiaCommand::Toggle { reply, .. } => { let _ = reply.send(Ok(UiaActionResult { success: false, message: "Toggle not yet implemented".into(), snapshot: None })); }
                    UiaCommand::Select { reply, .. } => { let _ = reply.send(Ok(UiaActionResult { success: false, message: "Select not yet implemented".into(), snapshot: None })); }
                    UiaCommand::Expand { reply, .. } => { let _ = reply.send(Ok(UiaActionResult { success: false, message: "Expand not yet implemented".into(), snapshot: None })); }
                    UiaCommand::Focus { reply, .. } => { let _ = reply.send(Ok(UiaActionResult { success: false, message: "Focus not yet implemented".into(), snapshot: None })); }
                    UiaCommand::Scroll { reply, .. } => { let _ = reply.send(Ok(UiaActionResult { success: false, message: "Scroll not yet implemented (use mouse_scroll)".into(), snapshot: None })); }
                    UiaCommand::QueryFocused { reply } => { let _ = reply.send(Ok(None)); }
                    UiaCommand::QueryControls { reply, .. } => { let _ = reply.send(Ok(Vec::new())); }
                    UiaCommand::QueryRegion { reply, .. } => { let _ = reply.send(Ok(Vec::new())); }
                    UiaCommand::ExpandSubtree { reply, .. } => { let _ = reply.send(Ok(Vec::new())); }
                    UiaCommand::ReadTextRows { reply } => { let _ = reply.send(Ok(Vec::new())); }
                }
            }
        }).ok();
        Self { tx }
    }

    async fn call<F, T>(&self, f: F, timeout_ms: u64) -> Result<T>
    where
        F: FnOnce(oneshot::Sender<Result<T>>) -> UiaCommand,
    {
        let (tx, rx) = oneshot::channel();
        self.tx.send(f(tx)).map_err(|_| anyhow!("UiaEngine channel closed"))?;
        tokio::time::timeout(Duration::from_millis(timeout_ms), rx).await.map_err(|_| anyhow!("UiaEngine timeout after {}ms", timeout_ms))?.map_err(|_| anyhow!("UiaEngine reply closed"))?
    }

    pub async fn snapshot_foreground(&self, max_nodes: usize, browser_tabs: bool) -> Result<UiSnapshot> {
        self.call(|tx| UiaCommand::SnapshotForeground { max_nodes, browser_tabs, reply: tx }, 4500).await
    }
    pub async fn snapshot_window(&self, hwnd: isize, max_nodes: usize) -> Result<UiSnapshot> {
        self.call(|tx| UiaCommand::SnapshotWindow { hwnd, max_nodes, reply: tx }, 4500).await
    }
    pub async fn list_windows(&self) -> Result<Vec<WindowInfo>> { self.call(|tx| UiaCommand::ListWindows { reply: tx }, 3000).await }
    pub async fn list_browser_tabs(&self) -> Result<Vec<BrowserTab>> { self.call(|tx| UiaCommand::ListBrowserTabs { reply: tx }, 3000).await }
    pub async fn activate_browser_tab(&self, hwnd: isize, title: String) -> Result<String> { self.call(|tx| UiaCommand::ActivateTab { hwnd, title, reply: tx }, 3000).await }
    pub async fn invoke(&self, id: String, name: Option<String>) -> Result<UiaActionResult> { self.call(|tx| UiaCommand::Invoke { id, name, reply: tx }, 4500).await }
    pub async fn set_value(&self, id: String, value: String) -> Result<UiaActionResult> { self.call(|tx| UiaCommand::SetValue { id, value, reply: tx }, 4500).await }
    pub async fn toggle(&self, id: String) -> Result<UiaActionResult> { self.call(|tx| UiaCommand::Toggle { id, reply: tx }, 4500).await }
    pub async fn select(&self, id: String) -> Result<UiaActionResult> { self.call(|tx| UiaCommand::Select { id, reply: tx }, 4500).await }
    pub async fn expand(&self, id: String, expand: bool) -> Result<UiaActionResult> { self.call(|tx| UiaCommand::Expand { id, expand, reply: tx }, 4500).await }
    pub async fn focus(&self, id: String) -> Result<UiaActionResult> { self.call(|tx| UiaCommand::Focus { id, reply: tx }, 4500).await }
    pub async fn scroll(&self, id: String, direction: String, amount: i32) -> Result<UiaActionResult> { self.call(|tx| UiaCommand::Scroll { id, direction, amount, reply: tx }, 4500).await }
    pub async fn query_focused(&self) -> Result<Option<UiNode>> { self.call(|tx| UiaCommand::QueryFocused { reply: tx }, 3000).await }
    pub async fn query_controls(&self, query: String) -> Result<Vec<UiNode>> { self.call(|tx| UiaCommand::QueryControls { query, reply: tx }, 3000).await }
    pub async fn query_region(&self, left: i32, top: i32, right: i32, bottom: i32) -> Result<Vec<UiNode>> { self.call(|tx| UiaCommand::QueryRegion { left, top, right, bottom, reply: tx }, 3000).await }
    pub async fn expand_subtree(&self, id: String) -> Result<Vec<UiNode>> { self.call(|tx| UiaCommand::ExpandSubtree { id, reply: tx }, 3000).await }
    pub async fn read_text_rows(&self) -> Result<Vec<String>> { self.call(|tx| UiaCommand::ReadTextRows { reply: tx }, 3000).await }
    // Alias used by watcher
    pub async fn capture_foreground(&self, max_nodes: usize, browser_tabs: bool) -> Result<UiSnapshot> { self.snapshot_foreground(max_nodes, browser_tabs).await }
}

fn synthetic_foreground_snapshot() -> UiSnapshot {
    // Try to get real foreground via EWMH; fallback to synthetic
    let mut win = WindowInfo { hwnd: 1, title: "Linux Desktop".into(), process_name: "gnome-shell".into(), class_name: "GnomeShell".into(), rect: Rect { left: 0, top: 0, right: 1920, bottom: 1080 }, is_minimized: false, is_maximized: true, is_foreground: true };
    if let Some(info) = x11_foreground_window_info() { win = info; }
    UiSnapshot { window: win, open_windows: x11_list_windows().unwrap_or_default(), browser_tabs: Vec::new(), nodes: Vec::new(), captured_ms: 4, is_sparse: true }
}

fn x11_foreground_window_info() -> Option<WindowInfo> {
    let (conn, _) = x11rb::connect(None).ok()?;
    let screen = &conn.setup().roots[0];
    let atom_active = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW").ok()?.reply().ok()?.atom;
    let reply = x11rb::protocol::xproto::get_property(&conn, false, screen.root, atom_active, x11rb::protocol::xproto::AtomEnum::WINDOW, 0,1).ok()?.reply().ok()?;
    if reply.value_len!=1 || reply.value.len()<4 { return None; }
    let xid = u32::from_ne_bytes(reply.value[0..4].try_into().ok()?);
    if xid==0 { return None; }
    x11_window_info(&conn, xid)
}

fn x11_window_info(conn: &x11rb::rust_connection::RustConnection, xid: u32) -> Option<WindowInfo> {
    use x11rb::protocol::xproto::{AtomEnum, get_property, get_geometry, translate_coordinates};
    let geom = get_geometry(conn, xid).ok()?.reply().ok()?;
    let screen = &conn.setup().roots[0];
    let trans = translate_coordinates(conn, xid, screen.root, geom.x, geom.y).ok()?.reply().ok()?;
    // _NET_WM_NAME
    let atom_utf8 = conn.intern_atom(false, b"UTF8_STRING").ok()?.reply().ok()?.atom;
    let atom_net_wm_name = conn.intern_atom(false, b"_NET_WM_NAME").ok()?.reply().ok()?.atom;
    let atom_wm_class = x11rb::protocol::xproto::Atom::from(67u32); // WM_CLASS is 67?
    let mut title = String::new();
    if let Ok(reply) = get_property(conn, false, xid, atom_net_wm_name, atom_utf8, 0, 1024).ok()?.reply() {
        if !reply.value.is_empty() { title = String::from_utf8_lossy(&reply.value).to_string(); }
    }
    if title.is_empty() {
        if let Ok(reply) = get_property(conn, false, xid, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 1024).ok()?.reply() {
            if !reply.value.is_empty() { title = String::from_utf8_lossy(&reply.value).to_string(); }
        }
    }
    let atom_net_wm_pid = conn.intern_atom(false, b"_NET_WM_PID").ok()?.reply().ok()?.atom;
    let mut proc = "unknown".to_string();
    if let Ok(reply) = get_property(conn, false, xid, atom_net_wm_pid, AtomEnum::CARDINAL, 0,1).ok()?.reply() {
        if reply.value_len==1 && reply.value.len()>=4 {
            let pid = u32::from_ne_bytes(reply.value[0..4].try_into().ok()?);
            if let Ok(exe) = std::fs::read_link(format!("/proc/{}/exe", pid)) {
                proc = exe.file_name().and_then(|s| s.to_str()).unwrap_or("unknown").to_string();
            }
        }
    }
    // WM_CLASS
    let mut class = String::new();
    if let Ok(reply) = get_property(conn, false, xid, AtomEnum::WM_CLASS, AtomEnum::STRING, 0,1024).ok()?.reply() {
        if !reply.value.is_empty() { class = String::from_utf8_lossy(&reply.value.split(|&b| b==0).next().unwrap_or(&[])).to_string(); }
    }
    Some(WindowInfo { hwnd: xid as isize, title, process_name: proc, class_name: class, rect: Rect { left: trans.dst_x as i32, top: trans.dst_y as i32, right: trans.dst_x as i32 + geom.width as i32, bottom: trans.dst_y as i32 + geom.height as i32 }, is_minimized: false, is_maximized: false, is_foreground: true })
}

fn x11_list_windows() -> Result<Vec<WindowInfo>> {
    let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11 connect: {e}"))?;
    let screen = &conn.setup().roots[0];
    let atom_clients = conn.intern_atom(false, b"_NET_CLIENT_LIST").ok()?.reply().ok()?.atom;
    let reply = x11rb::protocol::xproto::get_property(&conn, false, screen.root, atom_clients, x11rb::protocol::xproto::AtomEnum::WINDOW, 0, 1024).map_err(|e| anyhow!("{e}"))?.reply().map_err(|e| anyhow!("{e}"))?;
    let mut out = Vec::new();
    for chunk in reply.value.chunks_exact(4) {
        let xid = u32::from_ne_bytes(chunk.try_into().unwrap());
        if xid==0 { continue; }
        if let Some(info) = x11_window_info(&conn, xid) {
            if info.title.is_empty() || info.rect.width()<60 { continue; }
            if is_self_window(&info) { continue; }
            out.push(info);
            if out.len()>=60 { break; }
        }
    }
    Ok(out)
}

pub fn window_info_from_hwnd(hwnd: isize) -> Option<WindowInfo> {
    let (conn, _) = x11rb::connect(None).ok()?;
    x11_window_info(&conn, hwnd as u32)
}

pub fn is_zero_uia_gpu_process(proc: &str) -> bool {
    let low = proc.to_ascii_lowercase();
    // Linux GPU helper processes often named "chrome --type=gpu-process" etc. Without .exe
    low.contains("chrome") && low.contains("gpu") || low == "blender" // blender has no UIA
}

pub fn is_browser_process(proc: &str) -> bool {
    let low = proc.to_ascii_lowercase();
    low.contains("chrome") || low.contains("chromium") || low.contains("firefox") || low.contains("brave") || low.contains("msedge") || low == "dia" || low.contains("electron") || low.contains("opera") || low.contains("vivaldi") || low.contains("zen")
}

pub fn score_browser_tab_match(title: &str, patterns: &[String]) -> i32 {
    let low = title.to_ascii_lowercase();
    let mut best = 0;
    for pat in patterns {
        let p = pat.to_ascii_lowercase();
        if low == p { best = best.max(100); }
        else if low.starts_with(&p) || low.ends_with(&p) { best = best.max(88); }
        else if low.contains(&p) { best = best.max(74); }
        else {
            let words: Vec<&str> = p.split_whitespace().collect();
            if !words.is_empty() && words.iter().all(|w| low.contains(*w)) { best = best.max(60); }
        }
    }
    best
}

pub fn is_self_window(win: &WindowInfo) -> bool {
    win.process_name.eq_ignore_ascii_case("buadive") || win.title.eq_ignore_ascii_case("BUA Dive") || win.class_name.eq_ignore_ascii_case("Buadive")
}

pub fn enumerate_visible_windows() -> Vec<WindowInfo> { x11_list_windows().unwrap_or_default() }
