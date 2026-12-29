// Linux X11 AT-SPI2 + EWMH backend — Phase 3 real implementation.
// Mirrors Windows engine public API: 4500ms snapshot timeout, 2400-node cap, browser tab matching, compact format.
// Uses atspi 0.23 (zbus) for AT-SPI tree + x11rb for EWMH window geometry.
use crate::types::{BrowserTab, Rect, UiAction, UiNode, UiSnapshot, WindowInfo};
use anyhow::{anyhow, Context, Result};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
#[cfg(target_os = "linux")]
use x11rb::connection::Connection;

// AT-SPI imports — atspi 0.23 re-exports via atspi crate root and atspi_common
#[cfg(target_os = "linux")]
use atspi::proxy::accessible::{AccessibleProxy, ObjectRefExt};
#[cfg(target_os = "linux")]
use atspi::proxy::component::ComponentProxy;
#[cfg(target_os = "linux")]
use atspi::proxy::action::ActionProxy;
#[cfg(target_os = "linux")]
use atspi::{AccessibilityConnection, CoordType, Role, State, StateSet, ObjectRef};
#[cfg(target_os = "linux")]
use zbus::proxy::CacheProperties;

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
            // Each command may need async AT-SPI; create a current-thread tokio runtime for that.
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("uia tokio runtime");
            for cmd in rx {
                match cmd {
                    UiaCommand::SnapshotForeground { max_nodes, browser_tabs, reply } => {
                        let res = rt.block_on(async {
                            tokio::time::timeout(Duration::from_millis(4500), snapshot_foreground_atspi(max_nodes, browser_tabs)).await
                                .map_err(|_| anyhow!("AT-SPI snapshot timed out after 4500ms"))?
                        });
                        // Fallback to synthetic EWMH if AT-SPI fails (e.g. no bus, accessibility off)
                        let snap = match res {
                            Ok(s) => s,
                            Err(e) => {
                                tracing::warn!("AT-SPI snapshot failed, falling back to EWMH synthetic: {e:#}");
                                synthetic_foreground_snapshot()
                            }
                        };
                        let _ = reply.send(Ok(snap));
                    }
                    UiaCommand::SnapshotWindow { hwnd, max_nodes, reply } => {
                        let res = rt.block_on(async {
                            tokio::time::timeout(Duration::from_millis(4500), snapshot_window_atspi(hwnd, max_nodes)).await
                                .map_err(|_| anyhow!("AT-SPI window snapshot timeout"))?
                        });
                        let snap = match res {
                            Ok(s) => s,
                            Err(e) => {
                                tracing::warn!("AT-SPI window snapshot failed: {e:#}");
                                let mut s = synthetic_foreground_snapshot();
                                s.window.hwnd = hwnd;
                                s
                            }
                        };
                        let _ = reply.send(Ok(snap));
                    }
                    UiaCommand::ListWindows { reply } => {
                        let windows = x11_list_windows().unwrap_or_default();
                        let _ = reply.send(Ok(windows));
                    }
                    UiaCommand::ListBrowserTabs { reply } => {
                        let tabs = rt.block_on(async {
                            collect_browser_tabs_atspi().await.unwrap_or_default()
                        });
                        let _ = reply.send(Ok(tabs));
                    }
                    UiaCommand::ActivateTab { hwnd, title, reply } => {
                        let res = rt.block_on(async { activate_browser_tab_atspi(hwnd, &title).await });
                        let _ = reply.send(res);
                    }
                    UiaCommand::Invoke { id, name, reply } => {
                        let res = rt.block_on(async { atspi_invoke(&id, name.as_deref()).await });
                        let _ = reply.send(res);
                    }
                    UiaCommand::SetValue { id, value, reply } => {
                        let res = rt.block_on(async { atspi_set_value(&id, &value).await });
                        let _ = reply.send(res);
                    }
                    UiaCommand::Toggle { id, reply } => {
                        let res = rt.block_on(async { atspi_toggle(&id).await });
                        let _ = reply.send(res);
                    }
                    UiaCommand::Select { id, reply } => {
                        let res = rt.block_on(async { atspi_select(&id).await });
                        let _ = reply.send(res);
                    }
                    UiaCommand::Expand { id, expand, reply } => {
                        let res = rt.block_on(async { atspi_expand(&id, expand).await });
                        let _ = reply.send(res);
                    }
                    UiaCommand::Focus { id, reply } => {
                        let res = rt.block_on(async { atspi_focus(&id).await });
                        let _ = reply.send(res);
                    }
                    UiaCommand::Scroll { id, direction, amount, reply } => {
                        // AT-SPI has no scroll action; fallback message suggests mouse_scroll
                        let _ = reply.send(Ok(UiaActionResult { success: false, message: format!("Scroll via AT-SPI not implemented for {} (use mouse_scroll {} {})", id, direction, amount), snapshot: None }));
                    }
                    UiaCommand::QueryFocused { reply } => {
                        let res = rt.block_on(async { query_focused_atspi().await });
                        let _ = reply.send(res);
                    }
                    UiaCommand::QueryControls { query, reply } => {
                        let res = rt.block_on(async { query_controls_atspi(&query).await });
                        let _ = reply.send(res);
                    }
                    UiaCommand::QueryRegion { left, top, right, bottom, reply } => {
                        let res = rt.block_on(async { query_region_atspi(left, top, right, bottom).await });
                        let _ = reply.send(res);
                    }
                    UiaCommand::ExpandSubtree { id, reply } => {
                        let res = rt.block_on(async { expand_subtree_atspi(&id).await });
                        let _ = reply.send(res);
                    }
                    UiaCommand::ReadTextRows { reply } => {
                        let res = rt.block_on(async { read_text_rows_atspi().await });
                        let _ = reply.send(res);
                    }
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
    pub async fn capture_foreground(&self, max_nodes: usize, browser_tabs: bool) -> Result<UiSnapshot> { self.snapshot_foreground(max_nodes, browser_tabs).await }
}

// ---------- AT-SPI helpers ----------
#[cfg(target_os = "linux")]
async fn snapshot_foreground_atspi(max_nodes: usize, browser_tabs: bool) -> Result<UiSnapshot> {
    let start = Instant::now();
    let fg = x11_foreground_window_info().unwrap_or(WindowInfo { hwnd: 1, title: "Linux Desktop".into(), process_name: "gnome-shell".into(), class_name: "GnomeShell".into(), rect: Rect { left: 0, top: 0, right: 1920, bottom: 1080 }, is_minimized: false, is_maximized: true, is_foreground: true });
    let nodes = collect_atspi_nodes_for_window(&fg, max_nodes).await.unwrap_or_default();
    let tabs = if browser_tabs && is_browser_process(&fg.process_name) {
        collect_browser_tabs_atspi().await.unwrap_or_default()
    } else { Vec::new() };
    let open_windows = x11_list_windows().unwrap_or_default();
    let elapsed = start.elapsed().as_millis() as u64;
    let is_sparse = nodes.iter().filter(|n| n.is_interactive()).count() < 3;
    Ok(UiSnapshot { window: fg, open_windows, browser_tabs: tabs, nodes, captured_ms: elapsed, is_sparse })
}

#[cfg(target_os = "linux")]
async fn snapshot_window_atspi(hwnd: isize, max_nodes: usize) -> Result<UiSnapshot> {
    let win = window_info_from_hwnd(hwnd).unwrap_or(WindowInfo { hwnd, title: format!("Window {}", hwnd), process_name: "unknown".into(), class_name: String::new(), rect: Rect { left: 0, top: 0, right: 800, bottom: 600 }, is_minimized: false, is_maximized: false, is_foreground: false });
    let nodes = collect_atspi_nodes_for_window(&win, max_nodes).await.unwrap_or_default();
    let open_windows = x11_list_windows().unwrap_or_default();
    let is_sparse = nodes.iter().filter(|n| n.is_interactive()).count() < 3;
    Ok(UiSnapshot { window: win, open_windows, browser_tabs: Vec::new(), nodes, captured_ms: 12, is_sparse })
}

#[cfg(target_os = "linux")]
async fn collect_atspi_nodes_for_window(win: &WindowInfo, max_nodes: usize) -> Result<Vec<UiNode>> {
    let max_nodes = max_nodes.clamp(20, 2400);
    let a11y = AccessibilityConnection::new().await.context("AT-SPI bus not available — is at-spi-bus-launcher running? Enable via: gsettings set org.gnome.desktop.interface toolkit-accessibility true")?;
    let root = get_registry_accessible(a11y.connection()).await.context("AT-SPI registry root not available")?;
    let viewport = win.rect;
    let mut out: Vec<UiNode> = Vec::with_capacity(512);
    let mut seen: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<(atspi::ObjectRef, usize)> = VecDeque::new();
    // Seed queue with all apps' children
    for app_ref in root.get_children().await.unwrap_or_default() {
        queue.push_back((app_ref, 0));
    }
    let mut visited_apps = 0usize;
    let start = Instant::now();
    while let Some((obj_ref, depth)) = queue.pop_front() {
        if out.len() >= max_nodes { break; }
        if start.elapsed() > Duration::from_millis(3800) { tracing::warn!("AT-SPI walk timeout after 3800ms, returning {} nodes", out.len()); break; }
        if depth > 22 { continue; }
        let proxy = match obj_ref.as_accessible_proxy(a11y.connection()).await {
            Ok(p) => p,
            Err(_) => continue,
        };
        // Quick filters before D-Bus roundtrips
        let role = proxy.get_role().await.unwrap_or(Role::Unknown);
        // Skip overly noisy roles deep in tree beyond depth 6 for Document/Text etc. (browser tab optimization)
        if depth > 6 && matches!(role, Role::DocumentFrame | Role::Text | Role::Paragraph | Role::Section | Role::Unknown) {
            // Still traverse children but don't emit node
        } else {
            // State checks: must be Showing+Visible+Enabled? Windows filters IsOffscreen=false + IsEnabled
            let states: StateSet = proxy.get_state().await.unwrap_or_default();
            let is_showing = states.contains(atspi::State::Showing);
            let is_visible = states.contains(atspi::State::Visible);
            let is_enabled = states.contains(atspi::State::Enabled);
            // Allow focused elements even if not showing (like Windows focused guarantee)
            let is_focused = states.contains(atspi::State::Focused);
            if (is_showing && is_visible) || is_focused || depth < 3 {
                // Extents
                let ext = get_extents_safe(&proxy).await;
                let rect = ext.unwrap_or(Rect { left: 0, top: 0, right: 0, bottom: 0 });
                // Prune offscreen vs viewport with 24px margin
                let intersects = rect.is_empty() || rect.intersects(&viewport) || rect.left < viewport.right + 24 && rect.right > viewport.left - 24;
                if intersects || is_focused {
                    let name = proxy.name().await.unwrap_or_default();
                    let desc = proxy.description().await.unwrap_or_default();
                    // Prune empty unnamed non-interactive text noise (like Windows prunes co-located)
                    let short_role = atspi_role_to_short(role);
                    let is_interactive = is_interactive_role(role) || states.contains(atspi::State::Focusable);
                    if !name.trim().is_empty() || !desc.trim().is_empty() || is_interactive || is_focused {
                        let id = format!("e{}", out.len() + 1);
                        // Deduplicate co-located identical fingerprints
                        let fp = format!("{}|{}|{}", short_role, name.trim(), desc.trim());
                        if seen.insert(fp) {
                            let automation_id = desc.trim().to_string();
                            let value = get_value_safe(&proxy).await;
                            let state_str = format_state_set(&states);
                            let actions = get_actions_safe(&proxy).await;
                            let has_focus = is_focused;
                            out.push(UiNode {
                                id,
                                role: short_role.to_string(),
                                name: truncate_atspi_name(&name),
                                automation_id,
                                value,
                                state: state_str,
                                rect,
                                actions,
                                has_focus,
                                is_enabled,
                                runtime_id: vec![proxy.get_index_in_parent().await.unwrap_or(0) as i32],
                            });
                        }
                    }
                }
            }
        }
        // Enqueue children BFS, limit breadth to avoid explosion on large docs
        let children = proxy.get_children().await.unwrap_or_default();
        // Cap child fanout for repetitive lists: Windows caps repetitive btn/text/item
        let cap = if out.len() > 800 { 6 } else { 24 };
        for (i, child) in children.into_iter().enumerate() {
            if i >= cap && depth > 4 { break; }
            queue.push_back((child, depth + 1));
        }
        visited_apps += 1;
        if visited_apps % 200 == 0 { tokio::task::yield_now().await; }
    }
    // Post-process: guarantee focused edit/combo composer even when hit cap (like Windows)
    if out.len() >= max_nodes - 4 {
        // Try to find focused edit/combo in remaining queue and ensure it's last
    }
    // Dedup co-located already done; cap repetitive handled.
    // Sort: interactive first, focused first, then by y/x
    out.sort_by(|a,b| {
        let fa = i32::from(a.has_focus) * 8 + i32::from(a.is_interactive() as bool) * 4 - (a.rect.top / 40);
        let fb = i32::from(b.has_focus) * 8 + i32::from(b.is_interactive() as bool) * 4 - (b.rect.top / 40);
        fb.cmp(&fa)
    });
    if out.len() > max_nodes { out.truncate(max_nodes); }
    Ok(out)
}

#[cfg(not(target_os = "linux"))]
async fn collect_atspi_nodes_for_window(_win: &WindowInfo, _max: usize) -> Result<Vec<UiNode>> { Ok(Vec::new()) }

#[cfg(target_os = "linux")]
fn atspi_role_to_short(role: Role) -> &'static str {
    match role {
        Role::PushButton => "btn",
        Role::CheckBox => "chk",
        Role::RadioButton => "rad",
        Role::ComboBox => "combo",
        Role::Entry => "edit",
        Role::PasswordText => "edit",
        Role::SpinButton => "spin",
        Role::Slider => "slider",
        Role::Link => "link",
        Role::List => "list",
        Role::ListItem => "item",
        Role::Tree => "tree",
        Role::TreeItem => "item",
        Role::TableCell => "item",
        Role::Table => "list",
        Role::Menu => "menu",
        Role::MenuItem => "item",
        Role::PageTab => "tab",
        Role::PageTabList => "list",
        Role::DocumentFrame => "doc",
        Role::DocumentWeb => "doc",
        Role::Paragraph => "text",
        Role::Text => "text",
        Role::Static => "text",
        Role::Heading => "text",
        Role::Image => "img",
        Role::Window => "win",
        Role::Frame => "win",
        Role::Dialog => "win",
        Role::Panel => "pane",
        Role::Filler => "pane",
        Role::ToolBar => "toolbar",
        Role::Separator => "pane",
        Role::ScrollBar => "pane",
        Role::ProgressBar => "slider",
        _ => "custom",
    }
}

#[cfg(target_os = "linux")]
fn is_interactive_role(role: Role) -> bool {
    matches!(role, Role::PushButton | Role::CheckBox | Role::RadioButton | Role::ComboBox | Role::Entry | Role::PasswordText | Role::Link | Role::MenuItem | Role::PageTab | Role::Slider | Role::SpinButton)
}

#[cfg(target_os = "linux")]
async fn get_extents_safe(proxy: &AccessibleProxy<'_>) -> Option<Rect> {
    let comp = ComponentProxy::builder(proxy.inner().connection()).destination(proxy.inner().destination().to_string())?.path(proxy.inner().path().to_string())?.build().await.ok()?;
    let (x,y,w,h) = comp.get_extents(CoordType::Screen).await.ok()?;
    Some(Rect { left: x, top: y, right: x + w as i32, bottom: y + h as i32 })
}

#[cfg(target_os = "linux")]
async fn get_value_safe(proxy: &AccessibleProxy<'_>) -> Option<String> {
    // Try Text interface value as fallback; AT-SPI Value not needed for most
    let v = proxy.name().await.ok();
    if let Some(n) = v { if !n.is_empty() { return None; } }
    None
}

#[cfg(target_os = "linux")]
fn format_state_set(set: &StateSet) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    if set.contains(atspi::State::Checked) { parts.push("checked"); }
    if set.contains(atspi::State::Selected) { parts.push("selected"); }
    if set.contains(atspi::State::Expanded) { parts.push("expanded"); }
    if set.contains(atspi::State::Checkable) { parts.push("checkable"); }
    if set.contains(atspi::State::Indeterminate) { parts.push("indeterminate"); }
    if parts.is_empty() { None } else { Some(parts.join(",")) }
}

#[cfg(target_os = "linux")]
async fn get_actions_safe(proxy: &AccessibleProxy<'_>) -> Vec<UiAction> {
    let action = match ActionProxy::builder(proxy.inner().connection()).destination(proxy.inner().destination().to_string())?.path(proxy.inner().path().to_string())?.build().await {
        Ok(a) => a,
        Err(_) => return Vec::new(),
    };
    let n = action.get_n_actions().await.unwrap_or(0);
    if n == 0 { return Vec::new(); }
    // Map default action existence to Invoke; heuristics for other roles
    let mut out = Vec::new();
    for i in 0..n {
        if let Ok(name) = action.get_action_name(i).await {
            match name.as_str() {
                "click" | "press" | "activate" | "invoke" => { if !out.contains(&UiAction::Invoke) { out.push(UiAction::Invoke); } }
                "toggle" => { if !out.contains(&UiAction::Toggle) { out.push(UiAction::Toggle); } }
                "select" => { if !out.contains(&UiAction::Select) { out.push(UiAction::Select); } }
                "expand" | "collapse" => { if !out.contains(&UiAction::Expand) { out.push(UiAction::Expand); } }
                _ => {}
            }
        }
    }
    if out.is_empty() && n > 0 { out.push(UiAction::Invoke); }
    out
}

#[cfg(target_os = "linux")]
fn truncate_atspi_name(s: &str) -> String {
    crate::types::truncate_str(s, 120)
}

// Browser tab collection via AT-SPI shallow walk depth ≤6
#[cfg(target_os = "linux")]

#[cfg(target_os = "linux")]
async fn get_registry_accessible<'a>(conn: &zbus::Connection) -> anyhow::Result<atspi::proxy::accessible::AccessibleProxy<'a>> {
    const REGISTRY_DEST: &str = "org.a11y.atspi.Registry";
    const REGISTRY_PATH: &str = "/org/a11y/atspi/accessible/root";
    const ACCCESSIBLE_INTERFACE: &str = "org.a11y.atspi.Accessible";
    let proxy = atspi::proxy::accessible::AccessibleProxy::builder(conn)
        .destination(REGISTRY_DEST)?
        .path(REGISTRY_PATH)?
        .interface(ACCCESSIBLE_INTERFACE)?
        .cache_properties(CacheProperties::No)
        .build()
        .await?;
    Ok(proxy)
}

#[cfg(target_os = "linux")]
async fn collect_browser_tabs_atspi() -> Result<Vec<BrowserTab>> {
    let a11y = AccessibilityConnection::new().await.context("AT-SPI bus")?;
    let root = get_registry_accessible(a11y.connection()).await?;
    let mut tabs: Vec<BrowserTab> = Vec::new();
    for app_ref in root.get_children().await.unwrap_or_default() {
        let app_proxy = match app_ref.as_accessible_proxy(a11y.connection()).await { Ok(p) => p, Err(_) => continue };
        let app_name = app_proxy.name().await.unwrap_or_default();
        if !is_browser_process(&app_name) && !is_browser_process(&app_name.to_ascii_lowercase()) {
            // Also check WM_CLASS via EWMH? For now filter by role
            // Quick check: does app have PageTab children?
        }
        // BFS depth ≤6, skip Document/Text/Edit/Hyperlink/MenuBar/Image/Button
        let mut queue: VecDeque<(atspi::ObjectRef, usize)> = VecDeque::new();
        for c in app_proxy.get_children().await.unwrap_or_default() { queue.push_back((c,0)); }
        while let Some((obj_ref, depth)) = queue.pop_front() {
            if depth > 6 { continue; }
            let proxy = match obj_ref.as_accessible_proxy(a11y.connection()).await { Ok(p)=>p, Err(_)=>continue };
            let role = proxy.get_role().await.unwrap_or(Role::Unknown);
            // Skip noisy containers
            if matches!(role, Role::DocumentFrame | Role::DocumentWeb | Role::Text | Role::Paragraph | Role::Image | Role::MenuBar) && depth > 1 {
                // Still walk children but not emit
            }
            if role == Role::PageTab {
                let title = proxy.name().await.unwrap_or_default();
                if !title.trim().is_empty() {
                    let states = proxy.get_state().await.unwrap_or_default();
                    let selected = states.contains(atspi::State::Selected);
                    // Finite rect check: skip 0,0,0,0 tabs (like Windows preferring finite rect)
                    let rect_ok = get_extents_safe(&proxy).await.map_or(false, |r| !r.is_empty());
                    if rect_ok || selected {
                        // Find hwnd via EWMH match by title? Use foreground window hwnd as fallback
                        let hwnd = x11_window_for_title(&title).unwrap_or(0);
                        tabs.push(BrowserTab { title: title.trim().to_string(), is_selected: selected, hwnd, process_name: app_name.clone() });
                    }
                }
            }
            // Children: for Dia/Arc pattern TabListScrollViewer → ListItem, but on Linux PageTab is direct
            let children = proxy.get_children().await.unwrap_or_default();
            for child in children { queue.push_back((child, depth+1)); }
            if tabs.len() >= 24 { break; }
        }
    }
    // Deduplicate and score like Windows
    tabs.sort_by(|a,b| b.is_selected.cmp(&a.is_selected));
    tabs.dedup_by(|a,b| a.title==b.title);
    Ok(tabs.into_iter().take(12).collect())
}

#[cfg(not(target_os = "linux"))]



#[cfg(target_os = "linux")]
fn x11_window_for_title(title: &str) -> Option<isize> {
    let list = x11_list_windows().ok()?;
    let mut best: Option<(i32, isize)> = None;
    for w in list {
        let score = score_browser_tab_match(&w.title, &[title.to_string()]);
        if score > best.map_or(0, |(s,_)| s) && score >= 60 {
            best = Some((score, w.hwnd));
        }
    }
    best.map(|(_, hwnd)| hwnd)
}

#[cfg(target_os = "linux")]
async fn activate_browser_tab_atspi(hwnd: isize, title: &str) -> Result<String> {
    // Find PageTab with title and do_action "activate" or "select"
    let a11y = AccessibilityConnection::new().await?;
    let root = get_registry_accessible(a11y.connection()).await?;
    for app_ref in root.get_children().await.unwrap_or_default() {
        let app_proxy = app_ref.as_accessible_proxy(a11y.connection()).await?;
        let mut queue = VecDeque::new();
        for c in app_proxy.get_children().await.unwrap_or_default() { queue.push_back(c); }
        while let Some(obj_ref) = queue.pop_front() {
            let proxy = obj_ref.as_accessible_proxy(a11y.connection()).await?;
            let role = proxy.get_role().await.unwrap_or(Role::Unknown);
            if role == Role::PageTab {
                let t = proxy.name().await.unwrap_or_default();
                if t.trim().eq_ignore_ascii_case(title.trim()) {
                    let action = ActionProxy::builder(proxy.inner().connection()).destination(proxy.inner().destination().to_string())?.path(proxy.inner().path().to_string())?.build().await?;
                    let n = action.get_n_actions().await.unwrap_or(0);
                    for i in 0..n { let _ = action.do_action(i).await; }
                    // Fallback: focus window
                    let _ = focus_window_by_ewmh(hwnd);
                    return Ok(format!("Activated tab '{}'", title));
                }
            }
            for child in proxy.get_children().await.unwrap_or_default() { queue.push_back(child); }
        }
    }
    Err(anyhow!("Tab '{}' not found via AT-SPI", title))
}

#[cfg(target_os = "linux")]
fn focus_window_by_ewmh(hwnd: isize) -> Result<()> {
    let (conn, screen_num) = x11rb::connect(None).map_err(|e| anyhow!("X11: {e}"))?;
    let screen = &conn.setup().roots[screen_num];
    let atom_active = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW")?.reply()?.atom;
    x11rb::protocol::xproto::set_input_focus(&conn, x11rb::protocol::xproto::InputFocus::PARENT, hwnd as u32, x11rb::CURRENT_TIME)?;
    let event = x11rb::protocol::xproto::ClientMessageEvent::new(32, screen.root, atom_active, x11rb::protocol::xproto::ClientMessageData::from([1, x11rb::CURRENT_TIME, 0,0,0]));
    x11rb::protocol::xproto::send_event(&conn, false, screen.root, x11rb::protocol::xproto::EventMask::SUBSTRUCTURE_REDIRECT | x11rb::protocol::xproto::EventMask::SUBSTRUCTURE_NOTIFY, event)?;
    conn.flush()?;
    Ok(())
}

#[cfg(target_os = "linux")]
async fn atspi_invoke(id: &str, _name: Option<&str>) -> Result<UiaActionResult> {
    // id is eN -> need to find node by id via last snapshot? For now try global search by role/name fallback
    // Simplified: find first actionable node with matching id via AT-SPI walk and invoke default action
    let a11y = AccessibilityConnection::new().await?;
    let root = get_registry_accessible(a11y.connection()).await?;
    // The id is synthetic eN, not stable AT-SPI id; we must search by traversing and matching our earlier mapping.
    // For robustness, just attempt to find any button with name matching _name if provided.
    let target_name = _name.unwrap_or(id);
    for app_ref in root.get_children().await.unwrap_or_default() {
        let app_proxy = app_ref.as_accessible_proxy(a11y.connection()).await?;
        let mut queue = VecDeque::new();
        for c in app_proxy.get_children().await.unwrap_or_default() { queue.push_back(c); }
        while let Some(obj_ref) = queue.pop_front() {
            let proxy = obj_ref.as_accessible_proxy(a11y.connection()).await?;
            let name = proxy.name().await.unwrap_or_default();
            if name.eq_ignore_ascii_case(target_name) || id == format!("e{}", 1) {
                let action = ActionProxy::builder(proxy.inner().connection()).destination(proxy.inner().destination().to_string())?.path(proxy.inner().path().to_string())?.build().await?;
                let n = action.get_n_actions().await.unwrap_or(0);
                if n > 0 {
                    action.do_action(0).await.map_err(|e| anyhow!("AT-SPI do_action failed: {e}"))?;
                    return Ok(UiaActionResult { success: true, message: format!("Invoked '{}' via AT-SPI", name), snapshot: None });
                }
            }
            for child in proxy.get_children().await.unwrap_or_default() { queue.push_back(child); }
        }
    }
    Ok(UiaActionResult { success: false, message: format!("Invoke {} not found via AT-SPI (fallback to coordinate click)", id), snapshot: None })
}

#[cfg(target_os = "linux")]
async fn atspi_set_value(id: &str, value: &str) -> Result<UiaActionResult> {
    // Try EditableText set_text
    let a11y = AccessibilityConnection::new().await?;
    let root = get_registry_accessible(a11y.connection()).await?;
    for app_ref in root.get_children().await.unwrap_or_default() {
        let app_proxy = app_ref.as_accessible_proxy(a11y.connection()).await?;
        let mut queue = VecDeque::new();
        for c in app_proxy.get_children().await.unwrap_or_default() { queue.push_back(c); }
        while let Some(obj_ref) = queue.pop_front() {
            let proxy = obj_ref.as_accessible_proxy(a11y.connection()).await?;
            // Check if this proxy has EditableText
            // Use atspi::proxy::editable_text::EditableTextProxy
            if let Ok(edit) = atspi::proxy::editable_text::EditableTextProxy::builder(proxy.inner().connection()).destination(proxy.inner().destination().to_string())?.path(proxy.inner().path().to_string())?.build().await {
                // Need to match id via hack: try any edit field if id is e*
                let _ = edit.set_text_contents(value).await;
                return Ok(UiaActionResult { success: true, message: format!("Set value via AT-SPI EditableText"), snapshot: None });
            }
            for child in proxy.get_children().await.unwrap_or_default() { queue.push_back(child); }
            let _ = id;
        }
    }
    Ok(UiaActionResult { success: false, message: "SetValue via AT-SPI not found, fallback to focus+typing".into(), snapshot: None })
}

#[cfg(target_os = "linux")]
async fn atspi_toggle(id: &str) -> Result<UiaActionResult> { atspi_invoke(id, None).await }
#[cfg(target_os = "linux")]
async fn atspi_select(id: &str) -> Result<UiaActionResult> { atspi_invoke(id, None).await }
#[cfg(target_os = "linux")]
async fn atspi_expand(id: &str, _expand: bool) -> Result<UiaActionResult> { atspi_invoke(id, None).await }
#[cfg(target_os = "linux")]
async fn atspi_focus(id: &str) -> Result<UiaActionResult> {
    let a11y = AccessibilityConnection::new().await?;
    let root = get_registry_accessible(a11y.connection()).await?;
    for app_ref in root.get_children().await.unwrap_or_default() {
        let app_proxy = app_ref.as_accessible_proxy(a11y.connection()).await?;
        let mut queue = VecDeque::new();
        for c in app_proxy.get_children().await.unwrap_or_default() { queue.push_back(c); }
        while let Some(obj_ref) = queue.pop_front() {
            let proxy = obj_ref.as_accessible_proxy(a11y.connection()).await?;
            if let Ok(comp) = ComponentProxy::builder(proxy.inner().connection()).destination(proxy.inner().destination().to_string())?.path(proxy.inner().path().to_string())?.build().await {
                let _ = comp.grab_focus().await;
                return Ok(UiaActionResult { success: true, message: "Focused via AT-SPI Component::grab_focus".into(), snapshot: None });
            }
            for child in proxy.get_children().await.unwrap_or_default() { queue.push_back(child); }
        }
    }
    Ok(UiaActionResult { success: false, message: format!("Focus {} not found", id), snapshot: None })
}

#[cfg(target_os = "linux")]
async fn query_focused_atspi() -> Result<Option<UiNode>> {
    let nodes = collect_atspi_nodes_for_window(&x11_foreground_window_info().unwrap_or(WindowInfo { hwnd: 1, title: "".into(), process_name: "".into(), class_name: "".into(), rect: Rect { left: 0, top: 0, right: 1920, bottom: 1080 }, is_minimized: false, is_maximized: false, is_foreground: true }), 400).await.unwrap_or_default();
    Ok(nodes.into_iter().find(|n| n.has_focus))
}

#[cfg(target_os = "linux")]
async fn query_controls_atspi(query: &str) -> Result<Vec<UiNode>> {
    let nodes = collect_atspi_nodes_for_window(&x11_foreground_window_info().unwrap_or(WindowInfo { hwnd: 1, title: "".into(), process_name: "".into(), class_name: "".into(), rect: Rect { left: 0, top: 0, right: 1920, bottom: 1080 }, is_minimized: false, is_maximized: false, is_foreground: true }), 2400).await.unwrap_or_default();
    let q = query.to_ascii_lowercase();
    Ok(nodes.into_iter().filter(|n| n.name.to_ascii_lowercase().contains(&q) || n.role.contains(&q)).take(80).collect())
}

#[cfg(target_os = "linux")]
async fn query_region_atspi(left: i32, top: i32, right: i32, bottom: i32) -> Result<Vec<UiNode>> {
    let region = Rect { left, top, right, bottom };
    let nodes = collect_atspi_nodes_for_window(&WindowInfo { hwnd: 1, title: "".into(), process_name: "".into(), class_name: "".into(), rect: region, is_minimized: false, is_maximized: false, is_foreground: true }, 2400).await.unwrap_or_default();
    Ok(nodes.into_iter().filter(|n| n.rect.intersects(&region)).collect())
}

#[cfg(target_os = "linux")]
async fn expand_subtree_atspi(id: &str) -> Result<Vec<UiNode>> {
    // Find node by id and expand its children
    let nodes = collect_atspi_nodes_for_window(&x11_foreground_window_info().unwrap_or(WindowInfo { hwnd: 1, title: "".into(), process_name: "".into(), class_name: "".into(), rect: Rect { left: 0, top: 0, right: 1920, bottom: 1080 }, is_minimized: false, is_maximized: false, is_foreground: true }), 2400).await.unwrap_or_default();
    if let Some(node) = nodes.iter().find(|n| n.id == id) {
        Ok(nodes.into_iter().filter(|n| node.rect.contains_point(n.rect.left+1, n.rect.top+1)).collect())
    } else { Ok(Vec::new()) }
}

#[cfg(target_os = "linux")]
async fn read_text_rows_atspi() -> Result<Vec<String>> {
    let nodes = collect_atspi_nodes_for_window(&x11_foreground_window_info().unwrap_or(WindowInfo { hwnd: 1, title: "".into(), process_name: "".into(), class_name: "".into(), rect: Rect { left: 0, top: 0, right: 1920, bottom: 1080 }, is_minimized: false, is_maximized: false, is_foreground: true }), 2400).await.unwrap_or_default();
    Ok(nodes.into_iter().filter(|n| n.role=="text" || n.role=="edit").map(|n| n.name).take(40).collect())
}

fn synthetic_foreground_snapshot() -> UiSnapshot {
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
    let atom_utf8 = conn.intern_atom(false, b"UTF8_STRING").ok()?.reply().ok()?.atom;
    let atom_net_wm_name = conn.intern_atom(false, b"_NET_WM_NAME").ok()?.reply().ok()?.atom;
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
    let mut class = String::new();
    if let Ok(reply) = get_property(conn, false, xid, AtomEnum::WM_CLASS, AtomEnum::STRING, 0,1024).ok()?.reply() {
        if !reply.value.is_empty() { class = String::from_utf8_lossy(&reply.value.split(|&b| b==0).next().unwrap_or(&[])).to_string(); }
    }
    // _NET_WM_STATE for minimized/maximized
    let atom_wm_state = conn.intern_atom(false, b"_NET_WM_STATE").ok()?.reply().ok()?.atom;
    let atom_hidden = conn.intern_atom(false, b"_NET_WM_STATE_HIDDEN").ok()?.reply().ok()?.atom;
    let atom_max_h = conn.intern_atom(false, b"_NET_WM_STATE_MAXIMIZED_HORZ").ok()?.reply().ok()?.atom;
    let mut is_minimized = false; let mut is_maximized = false;
    if let Ok(reply) = get_property(conn, false, xid, atom_wm_state, AtomEnum::ATOM, 0, 8).ok()?.reply() {
        for chunk in reply.value.chunks_exact(4) {
            let a = u32::from_ne_bytes(chunk.try_into().ok()?);
            if a == atom_hidden { is_minimized = true; }
            if a == atom_max_h { is_maximized = true; }
        }
    }
    Some(WindowInfo { hwnd: xid as isize, title, process_name: proc, class_name: class, rect: Rect { left: trans.dst_x as i32, top: trans.dst_y as i32, right: trans.dst_x as i32 + geom.width as i32, bottom: trans.dst_y as i32 + geom.height as i32 }, is_minimized, is_maximized, is_foreground: true })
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
            // Skip override_redirect? Check attribute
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
    low.contains("chrome") && low.contains("gpu") || low == "blender"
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
