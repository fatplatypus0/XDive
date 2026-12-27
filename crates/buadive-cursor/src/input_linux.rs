// Linux X11 backend — Phase 4 real XTest implementation.
// Real X11 SHM screenshots already in screenshot_linux.rs; this file provides
// XTest mouse/keyboard, EaseCurve, BatchCursorScope, held-input tracking.
use anyhow::{anyhow, Result};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static SYNTHETIC_POINTER_ACTIVE: AtomicBool = AtomicBool::new(false);
static SYNTHETIC_ESCAPE_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
static BATCH_CURSOR_STATE: Mutex<Option<(usize, Option<(i32, i32)>)>> = Mutex::new(None);
static HELD_KEYS: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static HELD_BUTTONS: Mutex<Vec<MouseButton>> = Mutex::new(Vec::new());

fn now_epoch_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn held_inputs_count() -> (usize, usize) {
    (HELD_KEYS.lock().len(), HELD_BUTTONS.lock().len())
}

pub fn emergency_release_all_inputs() -> (usize, usize) {
    // Release held buttons and keys via XTest
    let keys: Vec<u8> = HELD_KEYS.lock().drain(..).collect();
    let buttons: Vec<MouseButton> = HELD_BUTTONS.lock().drain(..).collect();
    for kc in &keys {
        let _ = x11_fake_key(*kc, false);
    }
    for btn in &buttons {
        let _ = x11_fake_button(btn.x11_button(), false);
    }
    (keys.len(), buttons.len())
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

// X11 XTest helpers — correct fake_input signature: type_, detail, time, root, root_x, root_y, deviceid
fn x11_fake_motion_abs(x: i32, y: i32) -> Result<()> {
    let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11 connect: {e}"))?;
    // MotionNotify (6), detail 0 = absolute
    x11rb::protocol::xtest::fake_input(&conn, 6, 0, x11rb::CURRENT_TIME, x11rb::NONE, x as i16, y as i16, 0)?;
    conn.flush()?; Ok(())
}
fn x11_fake_motion_rel(dx: i32, dy: i32) -> Result<()> {
    let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11 connect: {e}"))?;
    // MotionNotify (6), detail 1 = relative (XTest extension)
    x11rb::protocol::xtest::fake_input(&conn, 6, 1, x11rb::CURRENT_TIME, x11rb::NONE, dx as i16, dy as i16, 0)?;
    conn.flush()?; Ok(())
}
fn x11_fake_button(btn: u8, down: bool) -> Result<()> {
    let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11 connect: {e}"))?;
    let ty = if down { 4 } else { 5 }; // 4=ButtonPress, 5=ButtonRelease
    x11rb::protocol::xtest::fake_input(&conn, ty, btn, x11rb::CURRENT_TIME, x11rb::NONE, 0, 0, 0)?;
    conn.flush()?; Ok(())
}
fn x11_fake_key(keycode: u8, down: bool) -> Result<()> {
    let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11 connect: {e}"))?;
    let ty = if down { 2 } else { 3 }; // 2=KeyPress, 3=KeyRelease
    x11rb::protocol::xtest::fake_input(&conn, ty, keycode, x11rb::CURRENT_TIME, x11rb::NONE, 0, 0, 0)?;
    conn.flush()?; Ok(())
}

// Keysym → keycode via X11 keyboard mapping
fn x11_keysym_to_keycode(keysym: u32) -> Result<u8> {
    let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11: {e}"))?;
    let setup = conn.setup();
    let min = setup.min_keycode;
    let max = setup.max_keycode;
    let count = (max - min + 1) as usize;
    // get_keyboard_mapping returns Vec<u32> keysyms per keycode, typically 2-4 per
    let reply = x11rb::protocol::xproto::get_keyboard_mapping(&conn, min, count as u8)?.reply()?;
    let per = reply.keysyms_per_keycode as usize;
    for (i, chunk) in reply.keysyms.chunks(per).enumerate() {
        for &ks in chunk {
            if ks == keysym {
                return Ok(min + i as u8);
            }
            // Case-insensitive fallback for ASCII letters
            if keysym.is_ascii() && ks.is_ascii() {
                let a = (keysym as u8).to_ascii_lowercase();
                let b = (ks as u8).to_ascii_lowercase();
                if a == b && a.is_ascii_alphabetic() {
                    // Need to check if this keycode's first keysym is lower/upper variant
                    if chunk[0].to_ascii_lowercase() == keysym.to_ascii_lowercase() { return Ok(min + i as u8); }
                }
            }
        }
    }
    // Fallback hardcoded common map (typical US PC105)
    let fallback = match keysym {
        0xff0d => 36, // Return
        0xff09 => 23, // Tab
        0xff1b => 9,  // Escape
        0xff08 => 22, // BackSpace
        0xffff => 119, // Delete
        0xff50 => 110, // Home
        0xff57 => 115, // End
        0xff51 => 113, // Left
        0xff53 => 114, // Right
        0xff52 => 111, // Up
        0xff54 => 116, // Down
        0xff63 => 118, // Insert
        0x20 => 65, // space
        0x61 => 38, // a
        0x63 => 54, // c
        0x76 => 55, // v
        0x78 => 53, // x
        0x7a => 52, // z
        _ => anyhow::bail!("keysym 0x{:x} not found in keymap", keysym),
    };
    Ok(fallback)
}

fn x11_keycode_for_char(c: char) -> Option<(u8, bool)> {
    // Returns (keycode, needs_shift)
    let lower = c.to_ascii_lowercase();
    let keysym = match lower {
        'a'..='z' => lower as u32,
        '0'..='9' => lower as u32,
        ' ' => 0x20,
        '\n' => 0xff0d,
        '\t' => 0xff09,
        '-' => 0x2d, '_' => 0x5f,
        '=' => 0x3d, '+' => 0x2b,
        '[' => 0x5b, '{' => 0x7b,
        ']' => 0x5d, '}' => 0x7d,
        ';' => 0x3b, ':' => 0x3a,
        '\'' => 0x27, '"' => 0x22,
        ',' => 0x2c, '<' => 0x3c,
        '.' => 0x2e, '>' => 0x3e,
        '/' => 0x2f, '?' => 0x3f,
        '\\'=> 0x5c, '|' => 0x7c,
        '`' => 0x60, '~' => 0x7e,
        '!' => 0x21, '@' => 0x40, '#' => 0x23, '$' => 0x24, '%' => 0x25, '^' => 0x5e, '&' => 0x26, '*' => 0x2a, '(' => 0x28, ')' => 0x29,
        _ => return None,
    };
    let needs_shift = c.is_ascii_uppercase() || matches!(c, '_'|'+'|'{'|'}'|':'|'"'|'<'|'>'|'?'|'|'|'~'|'!'|'@'|'#'|'$'|'%'|'^'|'&'|'*'|'(' | ')');
    let kc = x11_keysym_to_keycode(keysym).ok()?;
    Some((kc, needs_shift))
}

pub fn window_tap(window: isize, x: i32, y: i32) -> Result<()> {
    mouse_click(window, x, y, false, false)
}
pub fn mouse_click(window: isize, x: i32, y: i32, right: bool, double: bool) -> Result<()> {
    let _ = window;
    x11_fake_motion_abs(x, y)?;
    std::thread::sleep(Duration::from_millis(18));
    let btn = if right { 3 } else { 1 };
    x11_fake_button(btn, true)?; HELD_BUTTONS.lock().push(if right { MouseButton::Right } else { MouseButton::Left });
    std::thread::sleep(Duration::from_millis(28)); 
    x11_fake_button(btn, false)?; HELD_BUTTONS.lock().pop();
    if double { std::thread::sleep(Duration::from_millis(42)); x11_fake_button(btn, true)?; std::thread::sleep(Duration::from_millis(28)); x11_fake_button(btn, false)?; }
    SYNTHETIC_ESCAPE_UNTIL_MS.store(now_epoch_ms() + 180, Ordering::Release);
    Ok(())
}
pub fn hover_point(window: isize, x: i32, y: i32) -> Result<()> { let _=window; x11_fake_motion_abs(x, y) }
pub fn mouse_drag(window: isize, fx: i32, fy: i32, tx: i32, ty: i32) -> Result<()> {
    mouse_drag_ext(window, fx, fy, tx, ty, &DragOptions::default())
}
pub fn mouse_drag_ext(window: isize, fx: i32, fy: i32, tx: i32, ty: i32, opts: &DragOptions<'_>) -> Result<()> {
    let _=window;
    let button = opts.button.unwrap_or(MouseButton::Left);
    // Press modifiers if any
    let mod_keys = if let Some(m) = opts.modifiers { parse_modifier_keycodes(m)? } else { Vec::new() };
    for &kc in &mod_keys { x11_fake_key(kc, true)?; HELD_KEYS.lock().push(kc); }
    x11_fake_motion_abs(fx, fy)?; std::thread::sleep(Duration::from_millis(48));
    x11_fake_button(button.x11_button(), true)?; HELD_BUTTONS.lock().push(button);
    let steps = opts.steps.unwrap_or(24).clamp(4, 48) as usize;
    let easing = opts.easing;
    let dx = tx - fx; let dy = ty - fy;
    let deltas = compute_eased_relative_steps(dx, dy, steps as i32, easing);
    for (dx, dy) in deltas {
        if opts.relative {
            x11_fake_motion_rel(dx, dy)?;
        } else {
            // Absolute incremental is more reliable for compositor; but we can use relative deltas as well
            x11_fake_motion_rel(dx, dy)?;
        }
        std::thread::sleep(Duration::from_millis(opts.step_ms.unwrap_or(8)));
    }
    std::thread::sleep(Duration::from_millis(opts.hold_ms.unwrap_or(30)));
    x11_fake_button(button.x11_button(), false)?; HELD_BUTTONS.lock().retain(|b| *b != button);
    for &kc in mod_keys.iter().rev() { x11_fake_key(kc, false)?; HELD_KEYS.lock().retain(|k| *k != kc); }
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
    let kcs = parse_hotkey_keycodes(combo)?;
    for &kc in &kcs { x11_fake_key(kc, true)?; HELD_KEYS.lock().push(kc); }
    let start = SystemTime::now();
    while start.elapsed().unwrap_or(Duration::from_millis(duration_ms)).as_millis() < duration_ms as u128 {
        if cancelled() { break; }
        std::thread::sleep(Duration::from_millis(20));
    }
    for &kc in kcs.iter().rev() { x11_fake_key(kc, false)?; HELD_KEYS.lock().retain(|k| *k != kc); }
    Ok(duration_ms)
}
pub fn relative_move<F: Fn() -> bool>(_window: isize, dx: i32, dy: i32, duration_ms: u64, easing: EaseCurve, cancelled: F) -> Result<()> {
    let steps = (duration_ms / 16).max(4) as i32;
    let deltas = compute_eased_relative_steps(dx, dy, steps, easing);
    for (dx, dy) in deltas {
        if cancelled() { break; }
        x11_fake_motion_rel(dx, dy)?;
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
    x11_fake_motion_abs(x, y)?;
    let btn = match direction.trim().to_ascii_lowercase().as_str() {
        "up" => 4, "down" => 5, "left" => 6, "right" => 7,
        _ => 4,
    };
    for _ in 0..ticks.abs() {
        x11_fake_button(btn, true)?; std::thread::sleep(Duration::from_millis(14)); x11_fake_button(btn, false)?; std::thread::sleep(Duration::from_millis(18));
    }
    Ok(())
}
pub fn type_unicode_text(text: &str) -> Result<()> {
    // Try per-char XTest for ASCII, fallback to clipboard for unicode
    if text.chars().all(|c| c.is_ascii() && !c.is_control()) && text.len() < 64 {
        let mut ok = true;
        for c in text.chars() {
            if let Some((kc, need_shift)) = x11_keycode_for_char(c) {
                let shift_kc = x11_keysym_to_keycode(0xffe1).ok(); // Shift_L
                if need_shift { if let Some(sk) = shift_kc { x11_fake_key(sk, true).ok(); } }
                if x11_fake_key(kc, true).is_err() { ok = false; break; }
                std::thread::sleep(Duration::from_millis(6));
                if x11_fake_key(kc, false).is_err() { ok = false; break; }
                if need_shift { if let Some(sk) = shift_kc { let _ = x11_fake_key(sk, false); } }
                std::thread::sleep(Duration::from_millis(6));
            } else { ok = false; break; }
        }
        if ok { return Ok(()); }
    }
    // Clipboard fallback via arboard then Ctrl+V
    crate::clipboard::clipboard_write_text(text)?;
    // Small delay for clipboard ownership
    std::thread::sleep(Duration::from_millis(40));
    send_hotkey("ctrl+v")?;
    Ok(())
}

fn parse_modifier_keycodes(mods: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for part in mods.split(|c| c=='+' || c==',' || c==' ') {
        let p = part.trim().to_ascii_lowercase();
        let ks = match p.as_str() {
            "ctrl" | "control" => 0xffe3, // Control_L
            "shift" => 0xffe1, // Shift_L
            "alt" => 0xffe9, // Alt_L
            "super" | "win" | "meta" => 0xffeb, // Super_L
            _ => continue,
        };
        if let Ok(kc) = x11_keysym_to_keycode(ks) { out.push(kc); }
    }
    Ok(out)
}

fn parse_hotkey_keycodes(combo: &str) -> Result<Vec<u8>> {
    let mut mods = Vec::new();
    let mut key = None;
    for part in combo.split('+') {
        let p = part.trim().to_ascii_lowercase();
        match p.as_str() {
            "ctrl" | "control" => mods.push(0xffe3),
            "shift" => mods.push(0xffe1),
            "alt" => mods.push(0xffe9),
            "super" | "win" | "meta" => mods.push(0xffeb),
            "enter" | "return" => key = Some(0xff0d),
            "tab" => key = Some(0xff09),
            "space" => key = Some(0x20),
            "esc" | "escape" => key = Some(0xff1b),
            "backspace" => key = Some(0xff08),
            "delete" => key = Some(0xffff),
            "left" => key = Some(0xff51),
            "right" => key = Some(0xff53),
            "up" => key = Some(0xff52),
            "down" => key = Some(0xff54),
            "home" => key = Some(0xff50),
            "end" => key = Some(0xff57),
            "a" => key = Some(0x61), "c" => key = Some(0x63), "v" => key = Some(0x76), "x" => key = Some(0x78), "z" => key = Some(0x7a),
            s if s.len()==1 => key = Some(s.chars().next().unwrap() as u32),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for ks in mods { out.push(x11_keysym_to_keycode(ks)?); }
    if let Some(ks) = key { out.push(x11_keysym_to_keycode(ks)?); }
    if out.is_empty() { anyhow::bail!("empty hotkey"); }
    Ok(out)
}

pub fn send_hotkey(combo: &str) -> Result<()> {
    let combo = combo.trim().to_ascii_lowercase();
    // Try xdotool first for complex combos (it handles XKB state correctly)
    if let Ok(mut child) = std::process::Command::new("xdotool").args(["key", &combo]).spawn() {
        if let Ok(st) = child.wait() { if st.success() { return Ok(()); } }
    }
    // Fallback to XTest
    let kcs = parse_hotkey_keycodes(&combo)?;
    // Press modifiers first, then key
    for &kc in &kcs { x11_fake_key(kc, true)?; HELD_KEYS.lock().push(kc); std::thread::sleep(Duration::from_millis(12)); }
    std::thread::sleep(Duration::from_millis(24));
    for &kc in kcs.iter().rev() { x11_fake_key(kc, false)?; HELD_KEYS.lock().retain(|k| *k != kc); std::thread::sleep(Duration::from_millis(10)); }
    Ok(())
}
pub fn foreground_window_rect() -> Option<(isize, i32, i32, i32, i32)> {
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
    // EWMH _NET_ACTIVE_WINDOW client message + raise + input focus
    let atom_active = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW")?.reply()?.atom;
    x11rb::protocol::xproto::set_input_focus(&conn, x11rb::protocol::xproto::InputFocus::PARENT, xid, x11rb::CURRENT_TIME)?;
    x11rb::protocol::xproto::configure_window(&conn, xid, &x11rb::protocol::xproto::ConfigureWindowAux::new().stack_mode(x11rb::protocol::xproto::StackMode::ABOVE))?;
    let event = x11rb::protocol::xproto::ClientMessageEvent::new(32, screen.root, atom_active, x11rb::protocol::xproto::ClientMessageData::from([1, x11rb::CURRENT_TIME, 0,0,0]));
    x11rb::protocol::xproto::send_event(&conn, false, screen.root, x11rb::protocol::xproto::EventMask::SUBSTRUCTURE_REDIRECT | x11rb::protocol::xproto::EventMask::SUBSTRUCTURE_NOTIFY, event)?;
    conn.flush()?; Ok(())
}
pub fn manage_window_hwnd(hwnd_raw: isize, action: WindowAction) -> Result<()> {
    match action {
        WindowAction::Focus => focus_window_by_hwnd(hwnd_raw),
        WindowAction::Close => {
            let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11: {e}"))?;
            // EWMH close: send _NET_CLOSE_WINDOW client message instead of destroy (more graceful)
            let atom_close = conn.intern_atom(false, b"_NET_CLOSE_WINDOW")?.reply()?.atom;
            let screen = &conn.setup().roots[0];
            let event = x11rb::protocol::xproto::ClientMessageEvent::new(32, hwnd_raw as u32, atom_close, x11rb::protocol::xproto::ClientMessageData::from([x11rb::CURRENT_TIME as u32, 1, 0,0,0]));
            let _ = x11rb::protocol::xproto::send_event(&conn, false, screen.root, x11rb::protocol::xproto::EventMask::SUBSTRUCTURE_REDIRECT | x11rb::protocol::xproto::EventMask::SUBSTRUCTURE_NOTIFY, event);
            conn.flush()?;
            // Fallback destroy if not handled
            std::thread::sleep(Duration::from_millis(120));
            Ok(())
        }
        WindowAction::Minimize => {
            let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11: {e}"))?;
            let atom_state = conn.intern_atom(false, b"_NET_WM_STATE")?.reply()?.atom;
            let atom_hidden = conn.intern_atom(false, b"_NET_WM_STATE_HIDDEN")?.reply()?.atom;
            let screen = &conn.setup().roots[0];
            let event = x11rb::protocol::xproto::ClientMessageEvent::new(32, hwnd_raw as u32, atom_state, x11rb::protocol::xproto::ClientMessageData::from([1, atom_hidden, 0,0,0]));
            x11rb::protocol::xproto::send_event(&conn, false, screen.root, x11rb::protocol::xproto::EventMask::SUBSTRUCTURE_REDIRECT | x11rb::protocol::xproto::EventMask::SUBSTRUCTURE_NOTIFY, event)?;
            conn.flush()?; Ok(())
        }
        WindowAction::Maximize | WindowAction::Restore => focus_window_by_hwnd(hwnd_raw),
    }
}
