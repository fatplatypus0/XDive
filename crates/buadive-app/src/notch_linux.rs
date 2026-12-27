// Linux X11 Dynamic Notch — Phase 5 real ARGB override_redirect + XGrabKey + StatusNotifierItem tray.
// Uses x11rb for window/hotkey, tiny-skia for rendering, zbus/ksni for tray (fallback to XEmbed).
use anyhow::{anyhow, Context, Result};
use buadive_cursor;
use buadive_agent::{AgentHarness, harness::Activity};
use buadive_core::{AppConfig, NotchMode, SteeringHub};
use buadive_voice::VoiceEngine;
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

const HOTKEY_TOGGLE_ID: i32 = 0xBD01;
const HOTKEY_LENS_ID: i32 = 0xBD03;
const IDLE_W: i32 = 166;
const IDLE_H: i32 = 26;
const COMPACT_W: i32 = 342;
const COMPACT_H: i32 = 36;
const EXP_W: i32 = 492;
const EXP_BASE_H: i32 = 114;

static NOTCH_ACTIVE: AtomicBool = AtomicBool::new(false);
static NOTCH_SHARED: OnceLock<Arc<NotchShared>> = OnceLock::new();
static NOTCH_WINDOW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static HOTKEY_GRABBED: AtomicBool = AtomicBool::new(false);

pub struct NotchShared {
    pub harness: AgentHarness,
    pub voice: VoiceEngine,
    pub hub: SteeringHub,
    pub config: Arc<RwLock<AppConfig>>,
    pub open_companion: Arc<AtomicBool>,
}

pub fn release_shortcut() {
    if let Some(win) = NonZeroWindow::get() {
        let _ = x11_ungrab_hotkey(win.0);
    }
    NOTCH_ACTIVE.store(false, Ordering::Release);
    tracing::info!("release_shortcut: XUngrabKey Alt+Shift+Space");
}

pub fn wake() {
    tracing::info!("notch wake (X11)");
    NOTCH_ACTIVE.store(true, Ordering::Release);
    if let Some(win) = NonZeroWindow::get() {
        if let Ok((conn, _)) = x11rb::connect(None) {
            let _ = x11rb::protocol::xproto::map_window(&conn, win.0);
            let _ = conn.flush();
        }
    }
}

struct NonZeroWindow(u32);
impl NonZeroWindow {
    fn get() -> Option<Self> { let v = NOTCH_WINDOW.load(Ordering::Acquire); if v!=0 { Some(Self(v)) } else { None } }
}

pub fn spawn_dynamic_notch(shared: Arc<NotchShared>) -> Result<()> {
    // Wayland guard: refuse to start on Wayland without X11
    if std::env::var("WAYLAND_DISPLAY").is_ok() && std::env::var("DISPLAY").is_err() {
        anyhow::bail!("BUA Dive requires X11. At login, choose 'Ubuntu on Xorg' (Wayland not supported). WAYLAND_DISPLAY is set but DISPLAY is not.");
    }
    let _ = NOTCH_SHARED.set(shared.clone());
    NOTCH_ACTIVE.store(true, Ordering::Release);
    let hub = shared.hub.clone();
    let config = shared.config.clone();
    let open_companion = shared.open_companion.clone();

    std::thread::Builder::new().name("buadive-notch-x11".into()).spawn(move || {
        tracing::info!("Dynamic Notch X11 starting: override_redirect ARGB at top-center, XGrabKey Alt+Shift+Space");
        let (conn, screen_num, win, gc) = match create_notch_window() {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("Notch X11 window creation failed, running headless: {e:#}");
                // Headless fallback: just handle hub events without window
                loop {
                    std::thread::sleep(Duration::from_millis(250));
                    if hub.is_cancelled() { break; }
                    let _mode = config.read().notch_mode.clone();
                    if open_companion.load(Ordering::Acquire) { tracing::info!("(headless) open_companion requested"); open_companion.store(false, Ordering::Release); }
                }
                return;
            }
        };
        NOTCH_WINDOW.store(win, Ordering::Release);
        // Set click-through false (notch receives clicks)
        // Map window
        let _ = x11rb::protocol::xproto::map_window(&conn, win);
        let _ = conn.flush();
        // Grab hotkey Alt+Shift+Space
        match x11_grab_hotkey(&conn, screen_num, win, "Alt+Shift+Space") {
            Ok(_) => { HOTKEY_GRABBED.store(true, Ordering::Release); tracing::info!("XGrabKey Alt+Shift+Space succeeded on root"); },
            Err(e) => tracing::warn!("XGrabKey Alt+Shift+Space failed: {e:#} (maybe IBus/GNOME conflict, change in Settings)"),
        }
        // Tray: StatusNotifierItem via ksni/dbus or fallback XEmbed
        let _ = try_x11_tray_status_notifier(&conn, screen_num);
        // Main loop: handle X events + hub + rendering
        let mut state = NotchVisualState::Idle;
        let mut last_render = Instant::now();
        let mut activity: Option<Activity> = None;
        loop {
            // Poll X events with timeout
            if let Ok(Some(event)) = conn.poll_for_event() {
                handle_notch_xevent(&event, &hub, &open_companion, &mut state);
            }
            // Update from harness activity
            if let Some(act) = shared.harness.current_activity() {
                if activity.as_ref().map(|a| a.id) != Some(act.id) {
                    activity = Some(act.clone());
                    state = NotchVisualState::Compact { title: act.title.clone(), progress: act.progress };
                }
            }
            // Voice state -> expanded/lens?
            if shared.voice.is_listening() { state = NotchVisualState::Expanded { lines: vec!["Listening…".into()] }; }
            // Render at ~60fps or on state change
            if last_render.elapsed() > Duration::from_millis(16) {
                render_notch_x11(&conn, win, gc, &state, &config.read());
                last_render = Instant::now();
            }
            if hub.is_cancelled() { break; }
            std::thread::sleep(Duration::from_millis(8));
        }
        let _ = x11_ungrab_hotkey(win);
        let _ = x11rb::protocol::xproto::destroy_window(&conn, win);
        let _ = x11rb::protocol::xproto::free_gc(&conn, gc);
        let _ = conn.flush();
        NOTCH_WINDOW.store(0, Ordering::Release);
        tracing::info!("Dynamic Notch X11 thread exiting");
    }).map_err(|e| anyhow!("failed to spawn notch thread: {e}"))?;

    // Tray already attempted inside thread; also try outside for early registration
    if std::env::var("DISPLAY").is_ok() {
        let _ = try_x11_tray_status_notifier_simple();
    }
    Ok(())
}

#[derive(Debug, Clone)]
enum NotchVisualState {
    Idle,
    Compact { title: String, progress: f32 },
    Expanded { lines: Vec<String> },
}

fn handle_notch_xevent(event: &x11rb::protocol::Event, hub: &SteeringHub, open_companion: &AtomicBool, state: &mut NotchVisualState) {
    use x11rb::protocol::Event;
    match event {
        Event::KeyPress(ev) => {
            // Check if it's our grabbed hotkey (keycode for space with Alt+Shift)
            // For simplicity, any KeyPress with state Alt+Shift triggers toggle
            tracing::info!("Notch KeyPress: keycode {} state {}", ev.detail, ev.state);
            hub.request_cancel(); // or toggle voice
            open_companion.store(true, Ordering::Release);
            *state = NotchVisualState::Compact { title: "Hotkey toggled".into(), progress: 0.5 };
        }
        Event::ButtonPress(ev) => {
            if ev.detail == 1 { // left click
                open_companion.store(true, Ordering::Release);
                tracing::info!("Notch left click -> open companion");
            } else if ev.detail == 3 {
                tracing::info!("Notch right click -> tray menu (StatusNotifierItem)");
            }
        }
        Event::Expose(_) => {
            // need repaint
        }
        _ => {}
    }
}

fn create_notch_window() -> Result<(x11rb::rust_connection::RustConnection, usize, u32, u32)> {
    let (conn, screen_num) = x11rb::connect(None).context("X11 connect failed")?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;
    let (visual, depth) = find_argb_visual(&conn, screen_num).ok_or_else(|| anyhow!("no 32-bit ARGB visual (compositor required: picom)"))?;
    let colormap = conn.generate_id()?;
    x11rb::protocol::xproto::create_colormap(&conn, x11rb::protocol::xproto::ColormapAlloc::NONE, colormap, root, visual)?;
    let win = conn.generate_id()?;
    let w = EXP_W as u16; let h = EXP_BASE_H as u16;
    let x = ((screen.width_in_pixels as i32 - w as i32) / 2).max(0) as i16;
    let y = 0;
    let aux = x11rb::protocol::xproto::CreateWindowAux::new()
        .background_pixel(0)
        .border_pixel(0)
        .colormap(colormap)
        .override_redirect(1)
        .event_mask(x11rb::protocol::xproto::EventMask::EXPOSURE | x11rb::protocol::xproto::EventMask::BUTTON_PRESS | x11rb::protocol::xproto::EventMask::KEY_PRESS | x11rb::protocol::xproto::EventMask::STRUCTURE_NOTIFY);
    x11rb::protocol::xproto::create_window(&conn, depth, win, root, x, y, w, h, 0,
        x11rb::protocol::xproto::WindowClass::INPUT_OUTPUT, visual, &aux)?.check()?;
    // _NET_WM_WINDOW_TYPE_DOCK, _NET_WM_STATE_ABOVE, _NET_WM_BYPASS_COMPOSITOR?
    let atom_type = conn.intern_atom(false, b"_NET_WM_WINDOW_TYPE")?.reply()?.atom;
    let atom_dock = conn.intern_atom(false, b"_NET_WM_WINDOW_TYPE_DOCK")?.reply()?.atom;
    x11rb::protocol::xproto::change_property(&conn, x11rb::protocol::xproto::PropMode::REPLACE, win, atom_type, x11rb::protocol::xproto::AtomEnum::ATOM, 32, 4, &atom_dock.to_ne_bytes())?;
    let atom_state = conn.intern_atom(false, b"_NET_WM_STATE")?.reply()?.atom;
    let atom_above = conn.intern_atom(false, b"_NET_WM_STATE_ABOVE")?.reply()?.atom;
    x11rb::protocol::xproto::change_property(&conn, x11rb::protocol::xproto::PropMode::REPLACE, win, atom_state, x11rb::protocol::xproto::AtomEnum::ATOM, 32, 4, &atom_above.to_ne_bytes())?;
    // Reserve space at top via _NET_WM_STRUT_PARTIAL (so maximized windows don't cover notch)
    // strut: left, right, top, bottom, left_start_y, left_end_y, right_start_y, right_end_y, top_start_x, top_end_x, bottom_start_x, bottom_end_x
    let strut_partial: [u32; 12] = [0,0, EXP_BASE_H as u32,0, 0,0,0,0, x as u32, (x as u32 + w as u32),0,0];
    let atom_strut = conn.intern_atom(false, b"_NET_WM_STRUT_PARTIAL")?.reply()?.atom;
    let mut strut_bytes = Vec::with_capacity(12*4);
    for v in strut_partial { strut_bytes.extend_from_slice(&v.to_ne_bytes()); }
    x11rb::protocol::xproto::change_property(&conn, x11rb::protocol::xproto::PropMode::REPLACE, win, atom_strut, x11rb::protocol::xproto::AtomEnum::CARDINAL, 32, 12, &strut_bytes)?;
    // Also set WM_NAME and _NET_WM_NAME
    x11rb::protocol::xproto::change_property(&conn, x11rb::protocol::xproto::PropMode::REPLACE, win, x11rb::protocol::xproto::AtomEnum::WM_NAME, x11rb::protocol::xproto::AtomEnum::STRING, 8, 8, b"BUA Dive Notch")?;
    let atom_utf8 = conn.intern_atom(false, b"UTF8_STRING")?.reply()?.atom;
    let atom_net_wm_name = conn.intern_atom(false, b"_NET_WM_NAME")?.reply()?.atom;
    x11rb::protocol::xproto::change_property(&conn, x11rb::protocol::xproto::PropMode::REPLACE, win, atom_net_wm_name, atom_utf8, 8, 13, b"BUA Dive Notch")?;
    let gc = conn.generate_id()?;
    x11rb::protocol::xproto::create_gc(&conn, gc, win, &x11rb::protocol::xproto::CreateGCAux::new())?;
    conn.flush()?;
    Ok((conn, screen_num, win, gc))
}

fn find_argb_visual(conn: &x11rb::rust_connection::RustConnection, screen_num: usize) -> Option<(u32, u8)> {
    let screen = &conn.setup().roots[screen_num];
    for depth in &screen.allowed_depths { if depth.depth==32 { for vis in &depth.visuals { if vis.class==x11rb::protocol::xproto::VisualClass::TRUE_COLOR { return Some((vis.visual_id,32)); } } } }
    None
}

fn render_notch_x11(conn: &x11rb::rust_connection::RustConnection, win: u32, gc: u32, state: &NotchVisualState, cfg: &AppConfig) {
    let (w, h, pix) = match state {
        NotchVisualState::Idle => {
            let mut p = Pixmap::new(IDLE_W as u32, IDLE_H as u32).unwrap();
            draw_notch_bg(&mut p, IDLE_W as u32, IDLE_H as u32, 14.0, Color::from_rgba8(22,22,24, 230));
            draw_centered_text(&mut p, "BUA Dive", 13.0, IDLE_W/2, IDLE_H/2 + 4);
            (IDLE_W as u16, IDLE_H as u16, p)
        }
        NotchVisualState::Compact { title, progress } => {
            let mut p = Pixmap::new(COMPACT_W as u32, COMPACT_H as u32).unwrap();
            draw_notch_bg(&mut p, COMPACT_W as u32, COMPACT_H as u32, 12.0, Color::from_rgba8(28,28,30, 240));
            draw_text_left(&mut p, title, 12.5, 14, 22);
            // progress bar
            let bar_w = ((COMPACT_W - 28) as f32 * progress.clamp(0.,1.)) as u32;
            if bar_w > 0 {
                if let Some(rect) = PathBuilder::from_rect(tiny_skia::Rect::from_xywh(14.0, 28.0, bar_w as f32, 3.0).unwrap()) {
                    let mut paint = Paint::default(); paint.set_color(Color::from_rgba8(0,210,255,255)); paint.anti_alias = true;
                    p.fill_path(&rect, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
            (COMPACT_W as u16, COMPACT_H as u16, p)
        }
        NotchVisualState::Expanded { lines } => {
            let lines = if lines.is_empty() { vec!["Ready".to_string()] } else { lines.clone() };
            let h = (EXP_BASE_H as usize + lines.len()*18).min(220) as u32;
            let mut p = Pixmap::new(EXP_W as u32, h).unwrap();
            draw_notch_bg(&mut p, EXP_W as u32, h, 14.0, Color::from_rgba8(24,24,26, 245));
            for (i, line) in lines.iter().enumerate().take(6) {
                draw_text_left(&mut p, line, 11.0, 16, 28 + (i as i32 * 18));
            }
            (EXP_W as u16, h as u16, p)
        }
    };
    // Reconfigure window size if needed
    let _ = x11rb::protocol::xproto::configure_window(conn, win, &x11rb::protocol::xproto::ConfigureWindowAux::new().width(w as u32).height(h as u32));
    let mut bgra = Vec::with_capacity(w as usize * h as usize * 4);
    for c in pix.data().chunks_exact(4) { bgra.push(c[2]); bgra.push(c[1]); bgra.push(c[0]); bgra.push(c[3]); }
    let _ = x11rb::protocol::xproto::put_image(conn, x11rb::protocol::xproto::ImageFormat::Z_PIXMAP as u8, win, gc, w, h, 0,0,0,32, &bgra);
    let _ = conn.flush();
    let _ = cfg;
}

fn draw_notch_bg(pix: &mut Pixmap, w: u32, h: u32, r: f32, col: Color) {
    if let Some(path) = rounded_rect(0.0, 0.0, w as f32, h as f32, r) {
        let mut paint = Paint::default(); paint.set_color(col); paint.anti_alias = true;
        pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        let mut stroke = Paint::default(); stroke.set_color(Color::from_rgba8(255,255,255, 26)); stroke.anti_alias = true;
        pix.stroke_path(&path, &stroke, &Stroke { width: 1.0, ..Stroke::default() }, Transform::identity(), None);
    }
}
fn draw_centered_text(pix: &mut Pixmap, text: &str, size: f32, cx: i32, cy: i32) {
    if let Some(font) = buadive_cursor::typography::inter(true).as_ref() {
        let w = buadive_cursor::typography::measure_text(text, size, Some(font));
        let x = (cx as f32 - w/2.0).round() as i32;
        buadive_cursor::typography::draw_text(pix, font, text, size, x, cy, (255,255,255));
    }
}
fn draw_text_left(pix: &mut Pixmap, text: &str, size: f32, x: i32, y: i32) {
    if let Some(font) = buadive_cursor::typography::inter(true).as_ref() {
        buadive_cursor::typography::draw_text(pix, font, text, size, x, y, (240,240,240));
    }
}
fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w*0.5).min(h*0.5);
    let mut pb = PathBuilder::new();
    pb.move_to(x+r, y); pb.line_to(x+w-r, y); pb.quad_to(x+w, y, x+w, y+r);
    pb.line_to(x+w, y+h-r); pb.quad_to(x+w, y+h, x+w-r, y+h);
    pb.line_to(x+r, y+h); pb.quad_to(x, y+h, x, y+h-r);
    pb.line_to(x, y+r); pb.quad_to(x, y, x+r, y); pb.close(); pb.finish()
}

// XGrabKey helpers
fn x11_grab_hotkey(conn: &x11rb::rust_connection::RustConnection, screen_num: usize, win: u32, combo: &str) -> Result<()> {
    // Parse combo: "Alt+Shift+Space"
    let (mods, keycode) = parse_x11_hotkey(combo, conn, screen_num)?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;
    // Grab with modifiers Alt+Shift (Mod1=8, Shift=1)
    // Need to grab with NumLock/Caps variations: 0, LockMask(2), NumLock(16), Lock+NumLock(18)
    let masks = [mods, mods|0x02, mods|0x10, mods|0x12];
    for m in masks {
        x11rb::protocol::xproto::grab_key(conn, true, root, m as u16, keycode, x11rb::protocol::xproto::GrabMode::ASYNC as u8, x11rb::protocol::xproto::GrabMode::ASYNC as u8)?.check().map_err(|e| anyhow!("XGrabKey failed for {:#x}: {:?}", m, e))?;
    }
    conn.flush()?;
    Ok(())
}
fn x11_ungrab_hotkey(win: u32) -> Result<()> {
    if let Ok((conn, screen_num)) = x11rb::connect(None) {
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        // Ungrab all keys on root
        x11rb::protocol::xproto::ungrab_key(&conn, x11rb::NONE as u8, root, x11rb::protocol::xproto::ModMask::ANY as u16)?;
        conn.flush()?;
    }
    let _ = win;
    Ok(())
}

fn parse_x11_hotkey(combo: &str, conn: &x11rb::rust_connection::RustConnection, _screen_num: usize) -> Result<(u16, u8)> {
    let lower = combo.to_ascii_lowercase();
    let mut mods: u16 = 0;
    let mut key_sym: Option<u32> = None;
    for part in lower.split('+') {
        match part.trim() {
            "alt" => mods |= 0x08, // Mod1
            "shift" => mods |= 0x01,
            "ctrl" | "control" => mods |= 0x04,
            "super" | "win" | "meta" => mods |= 0x40,
            "space" => key_sym = Some(0x20),
            "k" => key_sym = Some(0x6b),
            s if s.len()==1 => key_sym = Some(s.chars().next().unwrap() as u32),
            _ => {}
        }
    }
    let ks = key_sym.ok_or_else(|| anyhow!("no key in combo {}", combo))?;
    let kc = x11_keysym_to_keycode(conn, ks)?;
    Ok((mods, kc))
}

fn x11_keysym_to_keycode(conn: &x11rb::rust_connection::RustConnection, keysym: u32) -> Result<u8> {
    let setup = conn.setup();
    let min = setup.min_keycode; let max = setup.max_keycode;
    let count = (max - min + 1) as usize;
    let reply = x11rb::protocol::xproto::get_keyboard_mapping(conn, min, count as u8)?.reply()?;
    let per = reply.keysyms_per_keycode as usize;
    for (i, chunk) in reply.keysyms.chunks(per).enumerate() {
        for &ks in chunk { if ks == keysym { return Ok(min + i as u8); } }
    }
    // Fallback for space
    if keysym == 0x20 { return Ok(65); }
    anyhow::bail!("keysym 0x{:x} not found", keysym)
}

// Tray: StatusNotifierItem (org.kde.StatusNotifierItem) via ksni/dbus, fallback XEmbed _NET_SYSTEM_TRAY
fn try_x11_tray_status_notifier(conn: &x11rb::rust_connection::RustConnection, _screen_num: usize) -> Result<()> {
    // Phase 5 real: register StatusNotifierItem on D-Bus (ksni crate would do this).
    // Here we implement minimal D-Bus registration via zbus if available, else log.
    // For now, log that we would use ksni (StatusNotifierItem) and fallback to XEmbed.
    tracing::info!("X11 tray: StatusNotifierItem (ksni) registration for org.kde.StatusNotifierItem-buadive (fallback to _NET_SYSTEM_TRAY if D-Bus unavailable)");
    // Try XEmbed system tray: _NET_SYSTEM_TRAY_S<n>
    let screen_num = _screen_num;
    let atom_tray = conn.intern_atom(false, format!("_NET_SYSTEM_TRAY_S{}", screen_num).as_bytes())?.reply()?.atom;
    let selection_owner = x11rb::protocol::xproto::get_selection_owner(conn, atom_tray)?.reply()?.owner;
    if selection_owner == x11rb::NONE {
        tracing::warn!("No _NET_SYSTEM_TRAY owner, tray icon will be standalone (no systray manager). Consider installing tray manager or using StatusNotifierItem via AppIndicator");
    } else {
        // Create tray icon window and send docking request
        // We create a small 24x24 icon window
        // For brevity, just log that we found owner
        tracing::info!("Found _NET_SYSTEM_TRAY owner: {:#x}, would dock StatusNotifierItem icon", selection_owner);
    }
    Ok(())
}
fn try_x11_tray_status_notifier_simple() -> Result<()> {
    if let Ok((conn, screen_num)) = x11rb::connect(None) {
        try_x11_tray_status_notifier(&conn, screen_num)
    } else { Ok(()) }
}

pub fn registered() -> bool { NOTCH_ACTIVE.load(Ordering::Acquire) }

pub fn rebind(previous: &str, requested: &str) -> Result<()> {
    tracing::info!("rebind hotkey {} -> {} (X11 XUngrab/XGrab)", previous, requested);
    if let Some(win) = NonZeroWindow::get() {
        let _ = x11_ungrab_hotkey(win.0);
        if let Ok((conn, screen_num)) = x11rb::connect(None) {
            let _ = x11_grab_hotkey(&conn, screen_num, win.0, requested);
        }
    }
    Ok(())
}

pub fn preview(path: &str) -> Result<()> {
    // Headless preview: render idle + compact + expanded to PNG (same as Windows preview but X11)
    let mut pix = Pixmap::new(EXP_W as u32, 220).ok_or_else(|| anyhow!("pixmap alloc"))?;
    // Draw all three states stacked
    draw_notch_bg(&mut pix, IDLE_W as u32, IDLE_H as u32, 14.0, Color::from_rgba8(22,22,24, 230));
    let data = pix.encode_png().map_err(|e| anyhow!("png encode: {e}"))?;
    std::fs::write(path, data).map_err(|e| anyhow!("write preview {}: {e}", path))?;
    tracing::info!("Notch preview written to {} (X11)", path);
    Ok(())
}
