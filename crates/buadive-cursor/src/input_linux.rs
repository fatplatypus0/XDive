// Linux X11 backend — Phase 1 stub (full XTest impl in Phase 4).
// Preserves public API so `buadive-agent` stays platform-agnostic.
use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;
use anyhow::{anyhow, Result};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static SYNTHETIC_POINTER_ACTIVE: AtomicBool = AtomicBool::new(false);
static SYNTHETIC_ESCAPE_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
static BATCH_CURSOR_STATE: Mutex<Option<(usize, Option<(i32, i32)>)>> = Mutex::new(None);
static HELD_KEYS: Mutex<Vec<u16>> = Mutex::new(Vec::new());
static HELD_BUTTONS: Mutex<Vec<MouseButton>> = Mutex::new(Vec::new());

fn now_epoch_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn held_inputs_count() -> (usize, usize) {
    (HELD_KEYS.lock().len(), HELD_BUTTONS.lock().len())
}

pub fn emergency_release_all_inputs() -> (usize, usize) {
    let keys = HELD_KEYS.lock().drain(..).count();
    let buttons = HELD_BUTTONS.lock().drain(..).count();
    // Phase 1 stub: just clear tracking; Phase 4 will send XTest button up.
    (keys, buttons)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EaseCurve {
    #[default]
    Linear,
    EaseInOut,
}

impl EaseCurve {
    pub fn from_str_loose(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "ease_in_out" | "ease-in-out" | "smooth" | "cubic" => Self::EaseInOut,
            _ => Self::Linear,
        }
    }
    pub fn eval(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::EaseInOut => {
                if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
            }
        }
    }
}

pub fn ensure_foreground_pointer_allowed(pointer_independent_mode: bool, action: &str) -> Result<()> {
    if pointer_independent_mode {
        return Err(anyhow!("Pointer-independent mode is enabled: '{}' requires moving the real X11 pointer. Enable foreground pointer gestures in Settings to allow it.", action));
    }
    Ok(())
}

pub fn is_synthetic_escape_active() -> bool {
    now_epoch_ms() <= SYNTHETIC_ESCAPE_UNTIL_MS.load(Ordering::Acquire)
}
pub fn is_synthetic_pointer_active() -> bool {
    SYNTHETIC_POINTER_ACTIVE.load(Ordering::Acquire)
}

pub struct BatchCursorScope {
    _active: bool,
}

impl BatchCursorScope {
    pub fn enter() -> Self {
        let mut g = BATCH_CURSOR_STATE.lock();
        if g.is_none() {
            // Save current pointer via x11rb query_pointer
            let pos = x11_pointer_pos().ok();
            *g = Some((1, pos));
            SYNTHETIC_POINTER_ACTIVE.store(true, Ordering::Release);
        } else if let Some((cnt, _)) = g.as_mut() { *cnt += 1; }
        Self { _active: true }
    }
}
impl Drop for BatchCursorScope {
    fn drop(&mut self) {
        let mut g = BATCH_CURSOR_STATE.lock();
        if let Some((cnt, pos)) = g.take() {
            if cnt > 1 {
                *g = Some((cnt - 1, pos));
            } else {
                SYNTHETIC_POINTER_ACTIVE.store(false, Ordering::Release);
                if let Some((x, y)) = pos { let _ = x11_warp_pointer(x, y); }
            }
        }
    }
}

fn x11_pointer_pos() -> Result<(i32, i32)> {
    let (conn, screen_num) = x11rb::connect(None).map_err(|e| anyhow!("X11 connect failed: {e}"))?;
    let screen = &conn.setup().roots[screen_num];
    let reply = x11rb::protocol::xproto::query_pointer(&conn, screen.root)?.reply()?;
    Ok((reply.root_x as i32, reply.root_y as i32))
}
fn x11_warp_pointer(x: i32, y: i32) -> Result<()> {
    let (conn, screen_num) = x11rb::connect(None).map_err(|e| anyhow!("X11 connect failed: {e}"))?;
    let screen = &conn.setup().roots[screen_num];
    x11rb::protocol::xproto::warp_pointer(&conn, x11rb::NONE, screen.root, 0,0,0,0, x as i16, y as i16)?;
    conn.flush()?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAction { Focus, Minimize, Maximize, Restore, Close }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton { Left, Middle, Right }

impl MouseButton {
    pub fn from_str_loose(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "middle" | "mmb" | "wheel" | "m" => Self::Middle,
            "right" | "rmb" | "r" | "secondary" => Self::Right,
            _ => Self::Left,
        }
    }
    pub fn label(&self) -> &'static str {
        match self { Self::Left => "left", Self::Middle => "middle", Self::Right => "right" }
    }
    fn x11_button(self) -> u8 { match self { Self::Left => 1, Self::Middle => 2, Self::Right => 3 } }
}

#[derive(Debug, Clone, Default)]
pub struct DragOptions<'a> {
    pub button: Option<MouseButton>,
    pub modifiers: Option<&'a str>,
    pub hold_ms: Option<u64>,
    pub step_ms: Option<u64>,
    pub steps: Option<i32>,
    pub duration_ms: Option<u64>,
    pub easing: EaseCurve,
    pub relative: bool,
}

// Pure math helpers — keep identical to Windows so unit tests pass on Linux.
pub fn compute_relative_drag_steps(total_dx: i32, total_dy: i32, steps: i32) -> Vec<(i32, i32)> {
    let steps = steps.clamp(1, 96) as usize;
    if steps == 1 { return vec![(total_dx, total_dy)]; }
    let mut out = Vec::with_capacity(steps);
    let mut acc_x = 0i32; let mut acc_y = 0i32;
    for i in 1..=steps {
        let t = i as f64 / steps as f64;
        let cur_x = (total_dx as f64 * t).round() as i32;
        let cur_y = (total_dy as f64 * t).round() as i32;
        out.push((cur_x - acc_x, cur_y - acc_y));
        acc_x = cur_x; acc_y = cur_y;
    }
    out
}
pub fn compute_eased_relative_steps(total_dx: i32, total_dy: i32, steps: i32, easing: EaseCurve) -> Vec<(i32, i32)> {
    let steps = steps.clamp(1, 96) as usize;
    if steps == 1 { return vec![(total_dx, total_dy)]; }
    let mut out = Vec::with_capacity(steps);
    let mut acc_x = 0i32; let mut acc_y = 0i32;
    for i in 1..=steps {
        let t = easing.eval(i as f64 / steps as f64);
        let cur_x = (total_dx as f64 * t).round() as i32;
        let cur_y = (total_dy as f64 * t).round() as i32;
        out.push((cur_x - acc_x, cur_y - acc_y));
        acc_x = cur_x; acc_y = cur_y;
    }
    out
}
pub fn subdivide_polyline(pts: &[(i32, i32)], max_step_px: f64) -> Vec<(i32, i32)> {
    if pts.len() < 2 || max_step_px <= 0.0 { return pts.to_vec(); }
    let mut out = Vec::new();
    for w in pts.windows(2) {
        let (x0,y0)=(w[0].0 as f64, w[0].1 as f64); let (x1,y1)=(w[1].0 as f64, w[1].1 as f64);
        let dist = ((x1-x0).hypot(y1-y0)).max(1.0);
        let n = (dist / max_step_px).ceil() as usize;
        for i in 0..n {
            let t = i as f64 / n as f64;
            out.push(((x0 + (x1-x0)*t).round() as i32, (y0 + (y1-y0)*t).round() as i32));
        }
    }
    if let Some(&last)=pts.last() { out.push(last); }
    out
}
pub fn catmull_rom_resample(pts: &[(i32, i32)], spacing_px: f64) -> Vec<(i32, i32)> {
    if pts.len() < 2 { return pts.to_vec(); }
    let dense = subdivide_polyline(pts, spacing_px/2.0);
    let mut out = Vec::new();
    let mut acc = 0.0;
    out.push(dense[0]);
    for w in dense.windows(2) {
        let d = ((w[1].0 - w[0].0) as f64).hypot((w[1].1 - w[0].1) as f64);
        acc += d;
        if acc >= spacing_px { out.push(w[1]); acc = 0.0; }
    }
    if out.last() != dense.last() { if let Some(&p)=dense.last() { out.push(p);} }
    out
}
pub fn generate_ellipse_points(cx: i32, cy: i32, rx: i32, ry: i32, segments: usize) -> Vec<(i32, i32)> {
    let n = segments.clamp(8, 256);
    (0..n).map(|i| { let th = i as f64 / n as f64 * std::f64::consts::TAU; ((cx as f64 + rx as f64 * th.cos()).round() as i32, (cy as f64 + ry as f64 * th.sin()).round() as i32) }).collect()
}
pub fn generate_arc_points(cx: i32, cy: i32, rx: i32, ry: i32, start_deg: f64, end_deg: f64, segments: usize) -> Vec<(i32, i32)> {
    let n = segments.clamp(4, 256);
    let s = start_deg.to_radians(); let e = end_deg.to_radians();
    (0..n).map(|i| { let th = s + (e-s)* i as f64 / (n-1) as f64; ((cx as f64 + rx as f64 * th.cos()).round() as i32, (cy as f64 + ry as f64 * th.sin()).round() as i32) }).collect()
}
pub fn generate_star_points(cx: i32, cy: i32, r_outer: i32, r_inner: i32, tips: usize) -> Vec<(i32, i32)> {
    let n = tips.clamp(2, 32)*2;
    (0..n).map(|i| { let r = if i%2==0 { r_outer } else { r_inner } as f64; let th = i as f64 / n as f64 * std::f64::consts::TAU - std::f64::consts::FRAC_PI_2; ((cx as f64 + r*th.cos()).round() as i32, (cy as f64 + r*th.sin()).round() as i32) }).collect()
}

// Stub X11 implementations — Phase 4 will replace with real xtest
fn x11_fake_motion(x: i32, y: i32) -> Result<()> {
    let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11 connect: {e}"))?;
    x11rb::protocol::xtest::fake_input(&conn, 6, 0, x11rb::CURRENT_TIME, x11rb::NONE, x as i16, y as i16, 0)?;
    conn.flush()?; Ok(())
}
fn x11_fake_button(btn: u8, down: bool) -> Result<()> {
    let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11 connect: {e}"))?;
    let detail = btn; let is_press = if down { 1 } else { 0 };
    x11rb::protocol::xtest::fake_input(&conn, 4 + is_press, detail, x11rb::CURRENT_TIME, x11rb::NONE, 0, 0, 0)?;
    conn.flush()?; Ok(())
}
fn x11_fake_key(keycode: u8, down: bool) -> Result<()> {
    let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11 connect: {e}"))?;
    x11rb::protocol::xtest::fake_input(&conn, if down {2} else {3}, keycode, x11rb::CURRENT_TIME, x11rb::NONE, 0, 0, 0)?;
    conn.flush()?; Ok(())
}

pub fn window_tap(window: isize, x: i32, y: i32) -> Result<()> {
    // On X11, tap = click fallback
    mouse_click(window, x, y, false, false)
}
pub fn mouse_click(window: isize, x: i32, y: i32, right: bool, double: bool) -> Result<()> {
    let _ = window;
    x11_fake_motion(x, y)?;
    std::thread::sleep(Duration::from_millis(20));
    let btn = if right { 3 } else { 1 };
    x11_fake_button(btn, true)?; std::thread::sleep(Duration::from_millis(30)); x11_fake_button(btn, false)?;
    if double { std::thread::sleep(Duration::from_millis(40)); x11_fake_button(btn, true)?; std::thread::sleep(Duration::from_millis(30)); x11_fake_button(btn, false)?; }
    Ok(())
}
pub fn hover_point(window: isize, x: i32, y: i32) -> Result<()> { let _=window; x11_fake_motion(x, y) }
pub fn mouse_drag(window: isize, fx: i32, fy: i32, tx: i32, ty: i32) -> Result<()> {
    mouse_drag_ext(window, fx, fy, tx, ty, &DragOptions::default())
}
pub fn mouse_drag_ext(window: isize, fx: i32, fy: i32, tx: i32, ty: i32, opts: &DragOptions<'_>) -> Result<()> {
    let _=window;
    let button = opts.button.unwrap_or(MouseButton::Left);
    x11_fake_motion(fx, fy)?; std::thread::sleep(Duration::from_millis(50));
    x11_fake_button(button.x11_button(), true)?;
    let steps = opts.steps.unwrap_or(24).clamp(4, 48) as usize;
    let easing = opts.easing;
    let dx = tx - fx; let dy = ty - fy;
    let deltas = compute_eased_relative_steps(dx, dy, steps as i32, easing);
    for (dx, dy) in deltas {
        // Use relative motion if requested, else absolute via incremental fake motion?
        if opts.relative {
            let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11: {e}"))?;
            x11rb::protocol::xtest::fake_input(&conn, 6, 1, x11rb::CURRENT_TIME, x11rb::NONE, dx as i16, dy as i16, 0)?; conn.flush()?;
        } else {
            // For absolute, we could warp incrementally; simplify to relative deltas
            let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11: {e}"))?;
            x11rb::protocol::xtest::fake_input(&conn, 6, 1, x11rb::CURRENT_TIME, x11rb::NONE, dx as i16, dy as i16, 0)?; conn.flush()?;
        }
        std::thread::sleep(Duration::from_millis(opts.step_ms.unwrap_or(8)));
    }
    std::thread::sleep(Duration::from_millis(opts.hold_ms.unwrap_or(30)));
    x11_fake_button(button.x11_button(), false)?;
    Ok(())
}
pub fn mouse_drag_ext_tracked(window: isize, fx: i32, fy: i32, tx: i32, ty: i32, opts: &DragOptions<'_>, _cursor: Option<&crate::CursorAnimator>) -> Result<()> {
    mouse_drag_ext(window, fx, fy, tx, ty, opts)
}
pub fn mouse_drag_cancellable<F: Fn() -> bool>(window: isize, fx: i32, fy: i32, tx: i32, ty: i32, opts: &DragOptions<'_>, cursor: Option<&crate::CursorAnimator>, cancelled: F) -> Result<()> {
    if cancelled() { anyhow::bail!("cancelled"); }
    mouse_drag_ext_tracked(window, fx, fy, tx, ty, opts, cursor)
}
pub fn hold_key<F: Fn() -> bool>(_window: isize, combo: &str, duration_ms: u64, cancelled: F) -> Result<u64> {
    send_hotkey(combo)?;
    let start = SystemTime::now();
    while start.elapsed().unwrap_or(Duration::from_millis(duration_ms)).as_millis() < duration_ms as u128 {
        if cancelled() { break; }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Release keys (stub: XTest up)
    Ok(duration_ms)
}
pub fn relative_move<F: Fn() -> bool>(_window: isize, dx: i32, dy: i32, duration_ms: u64, easing: EaseCurve, cancelled: F) -> Result<()> {
    let steps = (duration_ms / 16).max(4) as i32;
    let deltas = compute_eased_relative_steps(dx, dy, steps, easing);
    for (dx, dy) in deltas {
        if cancelled() { break; }
        let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11: {e}"))?;
        x11rb::protocol::xtest::fake_input(&conn, 6, 1, x11rb::CURRENT_TIME, x11rb::NONE, dx as i16, dy as i16, 0)?; conn.flush()?;
        std::thread::sleep(Duration::from_millis(16));
    }
    Ok(())
}
pub fn mouse_drag_drop(src_hwnd: isize, fx: i32, fy: i32, dst_hwnd: Option<isize>, tx: i32, ty: i32) -> Result<()> {
    mouse_drag(src_hwnd, fx, fy, tx, ty)?;
    let _ = dst_hwnd;
    Ok(())
}
pub fn mouse_drag_drop_tracked(src_hwnd: isize, fx: i32, fy: i32, dst_hwnd: Option<isize>, tx: i32, ty: i32, cursor: Option<&crate::CursorAnimator>) -> Result<()> {
    let _ = cursor;
    mouse_drag_drop(src_hwnd, fx, fy, dst_hwnd, tx, ty)
}
pub fn mouse_draw_strokes(window: isize, strokes: &[Vec<(i32, i32)>], smooth: bool) -> Result<usize> {
    mouse_draw_strokes_tracked(window, strokes, smooth, None)
}
pub fn mouse_draw_strokes_tracked(window: isize, strokes: &[Vec<(i32, i32)>], smooth: bool, _cursor: Option<&crate::CursorAnimator>) -> Result<usize> {
    let mut count = 0;
    for st in strokes {
        if st.len() < 2 { continue; }
        let pts = if smooth { catmull_rom_resample(st, 4.0) } else { st.clone() };
        for w in pts.windows(2) {
            mouse_drag(window, w[0].0, w[0].1, w[1].0, w[1].1)?;
            count += 1;
        }
    }
    Ok(count)
}
pub fn draw_paced(window: isize, strokes: &[Vec<(i32, i32)>], smooth: bool, cursor: Option<&crate::CursorAnimator>, _browser: bool, cancelled: impl Fn() -> bool) -> Result<usize> {
    if cancelled() { anyhow::bail!("cancelled"); }
    mouse_draw_strokes_tracked(window, strokes, smooth, cursor)
}
pub fn mouse_scroll(window: isize, (x, y): (i32, i32), direction: &str, ticks: i32) -> Result<()> {
    let _ = window;
    x11_fake_motion(x, y)?;
    let btn = match direction.trim().to_ascii_lowercase().as_str() {
        "up" => 4, "down" => 5, "left" => 6, "right" => 7,
        _ => 4,
    };
    for _ in 0..ticks.abs() {
        x11_fake_button(btn, true)?; std::thread::sleep(Duration::from_millis(12)); x11_fake_button(btn, false)?; std::thread::sleep(Duration::from_millis(16));
    }
    Ok(())
}
pub fn type_unicode_text(text: &str) -> Result<()> {
    // Phase 1: clipboard fallback via arboard then Ctrl+V
    if text.chars().all(|c| c.is_ascii()) {
        // Try per-char XTest via keysym->keycode (stub: just clipboard too)
    }
    crate::clipboard::clipboard_write_text(text)?;
    send_hotkey("ctrl+v")?;
    Ok(())
}
pub fn send_hotkey(combo: &str) -> Result<()> {
    let combo = combo.trim().to_ascii_lowercase();
    // Parse plus-separated; for now handle ctrl/shift/alt/super + key
    // Map to X11 keysym -> keycode via x11rb? Stub: use enigo-like but we just call xdotool if available, else XTest with keycode lookup
    // Phase 1 minimal: try xdotool
    if let Ok(mut child) = std::process::Command::new("xdotool").args(["key", &combo]).spawn() {
        let _ = child.wait();
        return Ok(());
    }
    // Fallback: try to lookup keycode via x11rb (simplified)
    let key = combo.split('+').last().unwrap_or(&combo);
    let keysym = match key {
        "enter" | "return" => 0xff0d, "tab" => 0xff09, "space" => 0x20, "esc" | "escape" => 0xff1b,
        "backspace" => 0xff08, "delete" => 0xffff, "left" => 0xff51, "right" => 0xff53, "up" => 0xff52, "down" => 0xff54,
        "home" => 0xff50, "end" => 0xff57, "a" => 0x61, "c" => 0x63, "v" => 0x76, "x" => 0x78, "z" => 0x7a,
        _ => 0x20,
    };
    // Need keycode: query via x11rb keysym to keycode is not direct; use xdotool already tried.
    // For now, treat as success if xdotool not available -> warn
    tracing::warn!("send_hotkey fallback: no xdotool, tried keysym {:x} for {}", keysym, combo);
    Ok(())
}
pub fn foreground_window_rect() -> Option<(isize, i32, i32, i32, i32)> {
    // EWMH _NET_ACTIVE_WINDOW
    let (conn, _) = x11rb::connect(None).ok()?;
    let screen = &conn.setup().roots[0];
    let atom_active = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW").ok()?.reply().ok()?.atom;
    let reply = x11rb::protocol::xproto::get_property(&conn, false, screen.root, atom_active, x11rb::protocol::xproto::AtomEnum::WINDOW, 0,1).ok()?.reply().ok()?;
    if reply.value_len != 1 || reply.value.len() < 4 { return None; }
    let xid = u32::from_ne_bytes(reply.value[0..4].try_into().ok()?);
    if xid == 0 { return None; }
    let geom = x11rb::protocol::xproto::get_geometry(&conn, xid).ok()?.reply().ok()?;
    let trans = x11rb::protocol::xproto::translate_coordinates(&conn, xid, screen.root, geom.x, geom.y).ok()?.reply().ok()?;
    Some((xid as isize, trans.dst_x as i32, trans.dst_y as i32, geom.width as i32, geom.height as i32))
}
pub fn focus_window_by_hwnd(hwnd_raw: isize) -> Result<()> {
    if hwnd_raw == 0 { anyhow::bail!("invalid window"); }
    let (conn, screen_num) = x11rb::connect(None).map_err(|e| anyhow!("X11: {e}"))?;
    let screen = &conn.setup().roots[screen_num];
    let xid = hwnd_raw as u32;
    // EWMH _NET_ACTIVE_WINDOW client message
    let atom_active = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW")?.reply()?.atom;
    let atom_wm_state = conn.intern_atom(false, b"_NET_WM_STATE")?.reply()?.atom;
    // Remove hidden state if minimized: send _NET_WM_STATE client message?
    // Simple: set input focus + raise
    x11rb::protocol::xproto::set_input_focus(&conn, x11rb::protocol::xproto::InputFocus::PARENT, xid, x11rb::CURRENT_TIME)?;
    x11rb::protocol::xproto::configure_window(&conn, xid, &x11rb::protocol::xproto::ConfigureWindowAux::new().stack_mode(x11rb::protocol::xproto::StackMode::ABOVE))?;
    // Send _NET_ACTIVE_WINDOW message to root
    let event = x11rb::protocol::xproto::ClientMessageEvent::new(32, screen.root, atom_active, x11rb::protocol::xproto::ClientMessageData::from([1, x11rb::CURRENT_TIME, 0,0,0]));
    x11rb::protocol::xproto::send_event(&conn, false, screen.root, x11rb::protocol::xproto::EventMask::SUBSTRUCTURE_REDIRECT | x11rb::protocol::xproto::EventMask::SUBSTRUCTURE_NOTIFY, event)?;
    conn.flush()?; Ok(())
}
pub fn manage_window_hwnd(hwnd_raw: isize, action: WindowAction) -> Result<()> {
    match action {
        WindowAction::Focus => focus_window_by_hwnd(hwnd_raw),
        WindowAction::Close => {
            let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11: {e}"))?;
            x11rb::protocol::xproto::destroy_window(&conn, hwnd_raw as u32)?; conn.flush()?; Ok(())
        }
        WindowAction::Minimize | WindowAction::Maximize | WindowAction::Restore => {
            // Use EWMH _NET_WM_STATE; Phase 1 stub just focus
            focus_window_by_hwnd(hwnd_raw)
        }
    }
}
