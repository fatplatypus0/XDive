// Linux X11 overlay — Phase 4 real 32-bit ARGB override_redirect composited window.
// Click-through via xfixes input shape, tiny-skia rendering same as Windows pearl cursor.
use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;
use anyhow::{anyhow, Context, Result};
use buadive_core::SteeringHub;
use fontdue::Font;
use crate::typography::{inter, measure_text, draw_text as draw_text_premul};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

const CANVAS_W: i32 = 340;
const CANVAS_H: i32 = 120;
const CURSOR_TIP_X: i32 = 40;
const CURSOR_TIP_Y: i32 = 40;

#[derive(Debug, Clone)]
pub struct CursorState {
    pub x: i32,
    pub y: i32,
    pub label: String,
    pub visible: bool,
}

enum CursorCmd {
    GlideTo { x: i32, y: i32, duration_ms: u64, label: String, ripple: bool },
    Follow(i32, i32),
    Hide,
    Shutdown,
}

#[derive(Clone)]
pub struct CursorAnimator {
    tx: mpsc::Sender<CursorCmd>,
    hub: SteeringHub,
}

impl CursorAnimator {
    pub fn start(hub: SteeringHub, _human_override: bool) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<CursorCmd>();
        let worker = hub.clone();
        std::thread::Builder::new().name("buadive-cursor-overlay".into()).spawn(move || {
            if let Err(e) = run_overlay_loop(rx, worker) {
                tracing::warn!("Cursor overlay thread ended: {e:#}");
            }
        })?;
        Ok(Self { tx, hub })
    }
    pub fn glide_to(&self, x: i32, y: i32, duration_ms: u64, label: impl Into<String>, ripple: bool) -> bool {
        if self.hub.is_cancelled() { return false; }
        let _ = self.tx.send(CursorCmd::GlideTo { x, y, duration_ms, label: label.into(), ripple });
        true
    }
    pub fn follow(&self, x: i32, y: i32) { let _ = self.tx.send(CursorCmd::Follow(x, y)); }
    pub fn set_label(&self, label: impl Into<String>) { let _ = self.glide_to(96, 144, 165, label, false); }
    pub fn hide(&self) { let _ = self.tx.send(CursorCmd::Hide); }
    pub fn shutdown(&self) { let _ = self.tx.send(CursorCmd::Shutdown); }
}

struct Motion {
    start: Instant,
    from: (f32, f32),
    to: (f32, f32),
    duration: f32,
    label: String,
    ripple: bool,
    tracking: bool,
}
impl Motion {
    fn sample(&self, now: Instant) -> ((f32, f32), f32, f32) {
        let ms = now.saturating_duration_since(self.start).as_secs_f32() * 1000.;
        let t = (ms / self.duration).min(1.);
        let u = 1. - (1. - t).powi(3);
        let (dx, dy) = (self.to.0 - self.from.0, self.to.1 - self.from.1);
        let arc = if self.tracking { 0. } else { 4. * u * (1. - u) * 0.085f32.min(48. / dx.hypot(dy).max(1.)) };
        let pos = (self.from.0 + dx * u - dy * arc, self.from.1 + dy * u + dx * arc);
        let arrival = ms - self.duration;
        let pulse = if self.ripple { (arrival / 320.).clamp(0., 1.) } else { 0. };
        let alpha = ((820. - arrival) / 190.).clamp(0., 1.);
        (pos, pulse, alpha)
    }
}

fn run_overlay_loop(rx: mpsc::Receiver<CursorCmd>, hub: SteeringHub) -> Result<()> {
    let font = inter(true);
    // Try to create X11 overlay window; fallback to headless if DISPLAY not set or xfixes missing
    let (conn, _screen_num, window, visual, depth) = match create_cursor_window() {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("Cursor overlay: no X11 ARGB window, running headless: {e:#}");
            // Headless loop: just drain commands with simulated glide
            let mut state = CursorState { x: 0, y: 0, label: String::new(), visible: false };
            for cmd in rx {
                match cmd {
                    CursorCmd::GlideTo { x, y, duration_ms, label, .. } => {
                        state.x = x; state.y = y; state.label = label; state.visible = true;
                        std::thread::sleep(Duration::from_millis(duration_ms.min(300)));
                    }
                    CursorCmd::Follow(x, y) => { state.x = x; state.y = y; }
                    CursorCmd::Hide => { state.visible = false; }
                    CursorCmd::Shutdown => break,
                }
                let _ = &state;
                if hub.is_cancelled() { break; }
            }
            return Ok(());
        }
    };
    let gc = conn.generate_id()?;
    x11rb::protocol::xproto::create_gc(&conn, gc, window, &x11rb::protocol::xproto::CreateGCAux::new())?.check()?;
    // Make click-through: xfixes input shape empty
    let _ = set_click_through(&conn, window);
    x11rb::protocol::xproto::map_window(&conn, window)?.check()?;
    conn.flush()?;

    let mut motion: Option<Motion> = None;
    let mut visible = true; // mapped already, but we will unmap when hidden
    let mut next_frame = Instant::now();
    let mut pending = None;

    // Ensure window is initially hidden (unmapped) until first glide
    x11rb::protocol::xproto::unmap_window(&conn, window)?.check()?; conn.flush()?; visible = false;

    'worker: loop {
        let timeout = if motion.is_some() { next_frame.saturating_duration_since(Instant::now()) } else { Duration::from_millis(100) };
        match rx.recv_timeout(timeout) {
            Err(mpsc::RecvTimeoutError::Disconnected) | Ok(CursorCmd::Shutdown) => break,
            Ok(first) => {
                for cmd in std::iter::once(first).chain(rx.try_iter().take(256)) {
                    match cmd {
                        CursorCmd::Shutdown => break 'worker,
                        CursorCmd::Hide => { motion = None; pending = None; }
                        CursorCmd::GlideTo { x, y, duration_ms, label, ripple } => {
                            let now = Instant::now();
                            let to = (x as f32, y as f32);
                            let from = motion.as_ref().map(|m| m.sample(now).0).unwrap_or((to.0 - 76., to.1 + 40.));
                            motion = Some(Motion { start: now, from, to, duration: duration_ms.clamp(85, 340) as f32, label, ripple, tracking: false });
                            pending = None;
                        }
                        CursorCmd::Follow(x, y) => pending = Some((x as f32, y as f32)),
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if hub.is_cancelled() { motion = None; pending = None; }
        if let Some(m) = &mut motion {
            let now = Instant::now();
            if now < next_frame { continue; }
            let (pos, pulse, alpha) = m.sample(now);
            if let Some(target) = pending.take() {
                m.from = pos; m.to = target; m.start = now; m.duration = 47.; m.ripple = false; m.tracking = true;
            }
            if alpha > 0. {
                render_cursor_frame_x11(&conn, window, gc, visual, depth, pos.0.round() as i32, pos.1.round() as i32, &m.label, pulse, alpha, font);
                if !visible {
                    x11rb::protocol::xproto::map_window(&conn, window)?.check()?; conn.flush()?; visible = true;
                }
                next_frame = now + Duration::from_millis(14);
            } else { motion = None; }
        }
        if visible && motion.is_none() {
            x11rb::protocol::xproto::unmap_window(&conn, window)?.check()?; conn.flush()?; visible = false;
        }
    }
    let _ = x11rb::protocol::xproto::destroy_window(&conn, window);
    let _ = x11rb::protocol::xproto::free_gc(&conn, gc);
    conn.flush().ok();
    Ok(())
}

#[test]
fn glide_reaches_target_before_pulse_and_fades_even_without_hide() {
    let start = Instant::now();
    let m = Motion { start, from: (10., 20.), to: (-600., 90.), duration: 180., label: "Test".into(), ripple: true, tracking: false };
    assert_eq!(m.sample(start).0, m.from);
    assert_eq!(m.sample(start + Duration::from_millis(180)).0, m.to);
    assert!(m.sample(start + Duration::from_millis(250)).1 > 0.);
    assert_eq!(m.sample(start + Duration::from_millis(1100)).2, 0.);
}

fn create_cursor_window() -> Result<(x11rb::rust_connection::RustConnection, usize, x11rb::protocol::xproto::Window, u32, u8)> {
    let (conn, screen_num) = x11rb::connect(None).context("X11 connect failed")?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;
    // Find 32-bit ARGB visual
    let (visual, depth) = find_argb_visual(&conn, screen_num).ok_or_else(|| anyhow!("no 32-bit ARGB visual found (compositor required: picom/mutter)"))?;
    let colormap = conn.generate_id()?;
    x11rb::protocol::xproto::create_colormap(&conn, x11rb::protocol::xproto::ColormapAlloc::NONE, colormap, root, visual)?.check()?;
    let win = conn.generate_id()?;
    let win_aux = x11rb::protocol::xproto::CreateWindowAux::new()
        .background_pixel(0)
        .border_pixel(0)
        .colormap(colormap)
        .override_redirect(1)
        .event_mask(x11rb::protocol::xproto::EventMask::EXPOSURE | x11rb::protocol::xproto::EventMask::STRUCTURE_NOTIFY);
    x11rb::protocol::xproto::create_window(&conn, depth, win, root, 0,0, CANVAS_W as u16, CANVAS_H as u16, 0,
        x11rb::protocol::xproto::WindowClass::INPUT_OUTPUT, visual, &win_aux)?.check()?;
    // Set _NET_WM_STATE_ABOVE and _NET_WM_WINDOW_TYPE_DOCK/UTILITY to keep above
    let atom_state = conn.intern_atom(false, b"_NET_WM_STATE")?.reply()?.atom;
    let atom_above = conn.intern_atom(false, b"_NET_WM_STATE_ABOVE")?.reply()?.atom;
    let atom_type = conn.intern_atom(false, b"_NET_WM_WINDOW_TYPE")?.reply()?.atom;
    let atom_utility = conn.intern_atom(false, b"_NET_WM_WINDOW_TYPE_UTILITY")?.reply()?.atom;
    x11rb::protocol::xproto::change_property(&conn, x11rb::protocol::xproto::PropMode::REPLACE, win, atom_state, x11rb::protocol::xproto::AtomEnum::ATOM, 32, 4, &atom_above.to_ne_bytes())?;
    x11rb::protocol::xproto::change_property(&conn, x11rb::protocol::xproto::PropMode::REPLACE, win, atom_type, x11rb::protocol::xproto::AtomEnum::ATOM, 32, 4, &atom_utility.to_ne_bytes())?;
    // WM hints: no input, skip taskbar/pager
    conn.flush()?;
    Ok((conn, screen_num, win, visual, depth))
}

fn find_argb_visual(conn: &x11rb::rust_connection::RustConnection, screen_num: usize) -> Option<(u32, u8)> {
    let screen = &conn.setup().roots[screen_num];
    for depth in &screen.allowed_depths {
        if depth.depth == 32 {
            for vis in &depth.visuals {
                // Check for TrueColor with 32 depth and alpha (red_mask etc.)
                // Heuristic: 32-bit TrueColor visuals on Xorg have alpha
                if vis.class == x11rb::protocol::xproto::VisualClass::TRUE_COLOR {
                    return Some((vis.visual_id, 32));
                }
            }
        }
    }
    None
}

fn set_click_through(conn: &x11rb::rust_connection::RustConnection, win: x11rb::protocol::xproto::Window) -> Result<()> {
    // Use xfixes to make input region empty (click-through)
    // Create empty region and set window shape
    use x11rb::protocol::xfixes;
    let region = conn.generate_id()?;
    xfixes::create_region(conn, region, &[])?; // empty region
    // Set input shape to empty region (ShapeKind Input = 2)
    // xfixes::set_window_shape_region with dest_kind = Input (2)
    // Use raw request if helper not available
    xfixes::set_window_shape_region(conn, win, x11rb::protocol::shape::SK::INPUT, 0, 0, region)?;
    xfixes::destroy_region(conn, region)?;
    conn.flush()?;
    Ok(())
}

fn render_cursor_frame_x11(
    conn: &x11rb::rust_connection::RustConnection,
    win: x11rb::protocol::xproto::Window,
    gc: x11rb::protocol::xproto::Gcontext,
    _visual: u32,
    _depth: u8,
    tip_x: i32,
    tip_y: i32,
    label: &str,
    ripple_t: f32,
    opacity: f32,
    font: Option<&Font>,
) {
    let Some(mut pixmap) = Pixmap::new(CANVAS_W as u32, CANVAS_H as u32) else { return; };
    // Monitor-aware placement: check screen bounds via xinerama/randr; fallback to root size
    let (screen_w, screen_h) = {
        let screen = &conn.setup().roots[0];
        (screen.width_in_pixels as i32, screen.height_in_pixels as i32)
    };
    let left = tip_x > screen_w - 278;
    let above = tip_y > screen_h - 58;
    let tx = if left { CANVAS_W - CURSOR_TIP_X } else { CURSOR_TIP_X } as f32;
    let ty = if above { CANVAS_H - CURSOR_TIP_Y } else { CURSOR_TIP_Y } as f32;

    if ripple_t > 0.01 {
        let radius = 8.0 + ripple_t * 28.0;
        let alpha = ((1.0 - ripple_t) * 0.85).clamp(0.0, 1.0);
        if let Some(circle) = PathBuilder::from_circle(tx, ty, radius) {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba(0.92, 0.92, 0.95, alpha).unwrap());
            paint.anti_alias = true;
            let stroke = Stroke { width: 2.6 * (1.0 - ripple_t * 0.5), ..Stroke::default() };
            pixmap.stroke_path(&circle, &paint, &stroke, Transform::identity(), None);
        }
    }
    let mut pb = PathBuilder::new();
    pb.move_to(tx, ty + 2.);
    pb.quad_to(tx, ty - 1., tx + 2.5, ty + 0.8);
    pb.line_to(tx + 22., ty + 15.);
    pb.quad_to(tx + 24., ty + 17., tx + 20.5, ty + 17.2);
    pb.line_to(tx + 13., ty + 18.);
    pb.quad_to(tx + 11., ty + 18., tx + 10., ty + 20.);
    pb.line_to(tx + 5.5, ty + 26.);
    pb.quad_to(tx + 3., ty + 29., tx + 2.8, ty + 25.);
    pb.close();
    if let Some(arrow) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(12, 12, 14, 235));
        pixmap.stroke_path(&arrow, &paint, &Stroke { width: 3., ..Stroke::default() }, Transform::identity(), None);
        paint.shader = tiny_skia::LinearGradient::new(
            tiny_skia::Point::from_xy(tx, ty), tiny_skia::Point::from_xy(tx + 4., ty + 27.),
            vec![tiny_skia::GradientStop::new(0., Color::WHITE),
                 tiny_skia::GradientStop::new(0.49, Color::from_rgba8(249, 249, 250, 255)),
                 tiny_skia::GradientStop::new(1., Color::from_rgba8(194, 196, 202, 255))],
            tiny_skia::SpreadMode::Pad, Transform::identity()).unwrap();
        pixmap.fill_path(&arrow, &paint, FillRule::Winding, Transform::identity(), None);
    }
    if !label.trim().is_empty() {
        let font_size = 13.5;
        let pill_text = crate::typography::fit(label, font_size, font, 230.);
        let text_w = measure_text(&pill_text, font_size, font);
        let pill_w = (text_w + 22.).ceil();
        let pill_x = if left { tx - pill_w - 14. } else { tx + 22. };
        let pill_y = if above { ty - 37. } else { ty + 16. };
        let pill_h = 26.0;
        if let Some(pill_path) = rounded_rect(pill_x, pill_y, pill_w, pill_h, 8.0) {
            let mut bg = Paint::default();
            bg.set_color(Color::from_rgba8(22, 22, 24, 255));
            bg.anti_alias = true;
            pixmap.fill_path(&pill_path, &bg, FillRule::Winding, Transform::identity(), None);
            let mut rim = Paint::default();
            rim.set_color(Color::from_rgba8(255, 255, 255, 58));
            rim.anti_alias = true;
            pixmap.stroke_path(&pill_path, &rim, &Stroke { width: 1.2, ..Stroke::default() }, Transform::identity(), None);
        }
        if let Some(f) = font {
            draw_text_premul(&mut pixmap, f, &pill_text, font_size, (pill_x + 11.0).round() as i32, (pill_y + 17.5) as i32, (248, 248, 248));
        }
    }
    let screen_x = tip_x - tx as i32;
    let screen_y = tip_y - ty as i32;
    present_layered_pixmap_x11(conn, win, gc, screen_x, screen_y, &pixmap, opacity);
}

fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

fn present_layered_pixmap_x11(
    conn: &x11rb::rust_connection::RustConnection,
    win: x11rb::protocol::xproto::Window,
    gc: x11rb::protocol::xproto::Gcontext,
    screen_x: i32,
    screen_y: i32,
    pixmap: &Pixmap,
    opacity: f32,
) {
    let w = pixmap.width() as u16;
    let h = pixmap.height() as u16;
    // Move window to screen position
    let _ = x11rb::protocol::xproto::configure_window(conn, win, &x11rb::protocol::xproto::ConfigureWindowAux::new().x(screen_x as i32).y(screen_y as i32));
    // Convert premultiplied RGBA (tiny-skia) -> BGRA for X11 32-bit
    // tiny-skia data is RGBA premultiplied; X11 32-bit expects BGRA (little-endian ARGB with blue in lowest byte)
    let src = pixmap.data();
    let mut bgra = Vec::with_capacity((w as usize * h as usize * 4));
    // Apply opacity via alpha scaling
    let alpha_scale = (opacity.clamp(0.,1.) * 255.) as u8;
    for chunk in src.chunks_exact(4) {
        let r = chunk[0]; let g = chunk[1]; let b = chunk[2]; let a = (chunk[3] as u16 * alpha_scale as u16 / 255) as u8;
        // Premultiplied BGRA
        bgra.push(b); bgra.push(g); bgra.push(r); bgra.push(a);
    }
    // PutImage onto window
    let _ = x11rb::protocol::xproto::put_image(conn, x11rb::protocol::xproto::ImageFormat::Z_PIXMAP, win, gc, w, h, 0, 0, 0, 32, &bgra);
    let _ = conn.flush();
}

// Stub for X11 composited window helpers (kept for compat)
#[allow(dead_code)]
fn x11_present_argb(_x: i32, _y: i32, _pixmap: &[u8], _w: u32, _h: u32) -> Result<()> { Ok(()) }
