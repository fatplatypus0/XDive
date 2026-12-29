// Linux X11 annotate overlay — Phase 4 real 32-bit ARGB override_redirect window.
// Full-screen click-through overlay rendering boxes/circles/arrows/lines/labels via tiny-skia.
use x11rb::connection::Connection;
use anyhow::{anyhow, Context, Result};
use fontdue::Font;
use crate::typography::{inter, measure_text, draw_text as draw_text_premul};
use serde::{Deserialize, Serialize};
use std::sync::{mpsc, OnceLock};
use std::time::{Duration, Instant};
use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum AnnotationItem {
    #[serde(alias = "rect", alias = "highlight")]
    Box { x: i32, y: i32, width: i32, height: i32, #[serde(default)] color: Option<String>, #[serde(default)] label: Option<String>, #[serde(default)] fill_alpha: Option<u8> },
    #[serde(alias = "oval", alias = "ellipse")]
    Circle { cx: i32, cy: i32, rx: i32, #[serde(default)] ry: Option<i32>, #[serde(default)] color: Option<String>, #[serde(default)] label: Option<String> },
    Arrow { from_x: i32, from_y: i32, to_x: i32, to_y: i32, #[serde(default)] color: Option<String>, #[serde(default)] label: Option<String> },
    #[serde(alias = "polyline", alias = "stroke", alias = "freehand")]
    Line { points: Vec<(i32, i32)>, #[serde(default)] color: Option<String>, #[serde(default)] width: Option<f32> },
    #[serde(alias = "text", alias = "callout")]
    Label { x: i32, y: i32, text: String, #[serde(default)] color: Option<String> },
}

impl AnnotationItem {
    pub fn compute_bounds(&self) -> (i32, i32, i32, i32) {
        match self {
            AnnotationItem::Box { x, y, width, height, .. } => (*x, *y, *x + *width, *y + *height),
            AnnotationItem::Circle { cx, cy, rx, ry, .. } => {
                let ry_val = ry.unwrap_or(*rx);
                (*cx - *rx, *cy - ry_val, *cx + *rx, *cy + ry_val)
            },
            AnnotationItem::Arrow { from_x, from_y, to_x, to_y, .. } => ((*from_x).min(*to_x), (*from_y).min(*to_y), (*from_x).max(*to_x), (*from_y).max(*to_y)),
            AnnotationItem::Line { points, .. } => {
                let mut l=i32::MAX; let mut t=i32::MAX; let mut r=i32::MIN; let mut b=i32::MIN;
                for (x,y) in points { l=l.min(*x); t=t.min(*y); r=r.max(*x); b=b.max(*y); }
                (l,t,r,b)
            }
            AnnotationItem::Label { x, y, .. } => (*x-10, *y-10, *x+120, *y+18),
        }
    }
    pub fn parse_color(&self) -> Option<String> { None }
}

enum AnnotateCmd { Show { items: Vec<AnnotationItem>, duration_ms: u64, append: bool }, Clear }

static OVERLAY: OnceLock<mpsc::Sender<AnnotateCmd>> = OnceLock::new();

fn overlay_tx() -> Result<&'static mpsc::Sender<AnnotateCmd>> {
    if let Some(tx) = OVERLAY.get() { return Ok(tx); }
    let (tx, rx) = mpsc::channel::<AnnotateCmd>();
    std::thread::Builder::new().name("buadive-screen-annotate".into()).spawn(move || {
        if let Err(e) = run_annotate_loop(rx) { tracing::warn!("Annotation overlay loop ended: {e:#}"); }
    })?;
    let _ = OVERLAY.set(tx);
    OVERLAY.get().ok_or_else(|| anyhow!("failed to initialize screen annotation overlay"))
}

pub fn show_screen_annotations(items: Vec<AnnotationItem>, duration_ms: u64, append: bool) -> Result<usize> {
    if items.is_empty() { return Err(anyhow!("annotate_screen requires at least one annotation item")); }
    let count = items.len();
    overlay_tx()?.send(AnnotateCmd::Show { items, duration_ms, append }).map_err(|_| anyhow!("screen annotation overlay channel closed"))?;
    Ok(count)
}

pub fn clear_screen_annotations() -> Result<()> {
    if let Some(tx) = OVERLAY.get() { let _ = tx.send(AnnotateCmd::Clear); }
    Ok(())
}

pub fn preview(items: &[AnnotationItem]) -> Vec<u8> {
    // Render headless PNG for preview (same as Windows preview but without window)
    let screen_w = 1920; let screen_h = 1080;
    if let Some(pix) = render_annotations_to_pixmap(items, screen_w, screen_h) {
        return pix.encode_png().unwrap_or_default();
    }
    Vec::new()
}

fn run_annotate_loop(rx: mpsc::Receiver<AnnotateCmd>) -> Result<()> {
    // Try to create X11 full-screen ARGB window
    let (conn, _screen_num, window, gc, screen_w, screen_h) = match create_annotate_window() {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("Annotate overlay: no X11 window, headless mode: {e:#}");
            let mut current: Vec<AnnotationItem> = Vec::new();
            for cmd in rx {
                match cmd {
                    AnnotateCmd::Show { items, duration_ms: _, append } => {
                        if !append { current.clear(); }
                        current.extend(items);
                        tracing::info!("Annotations ({} items) headless", current.len());
                    }
                    AnnotateCmd::Clear => { current.clear(); }
                }
            }
            return Ok(());
        }
    };
    let _ = set_click_through(&conn, window);
    x11rb::protocol::xproto::map_window(&conn, window).ok();
    conn.flush().ok();
    // Initially hidden
    x11rb::protocol::xproto::unmap_window(&conn, window).ok(); conn.flush().ok();
    let mut current: Vec<AnnotationItem> = Vec::new();
    let mut hide_at: Option<Instant> = None;
    let mut visible = false;

    loop {
        let timeout = hide_at.map(|t| t.saturating_duration_since(Instant::now())).unwrap_or(Duration::from_millis(200));
        match rx.recv_timeout(timeout) {
            Ok(AnnotateCmd::Show { items, duration_ms, append }) => {
                if !append { current.clear(); }
                current.extend(items);
                if duration_ms > 0 { hide_at = Some(Instant::now() + Duration::from_millis(duration_ms)); } else { hide_at = None; }
                render_and_present(&conn, window, gc, &current, screen_w, screen_h);
                if !visible { x11rb::protocol::xproto::map_window(&conn, window).ok(); conn.flush().ok(); visible = true; }
            }
            Ok(AnnotateCmd::Clear) => {
                current.clear(); hide_at = None;
                x11rb::protocol::xproto::unmap_window(&conn, window).ok(); conn.flush().ok(); visible = false;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(t) = hide_at { if Instant::now() >= t { current.clear(); hide_at = None; x11rb::protocol::xproto::unmap_window(&conn, window).ok(); conn.flush().ok(); visible = false; } }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = x11rb::protocol::xproto::destroy_window(&conn, window);
    let _ = x11rb::protocol::xproto::free_gc(&conn, gc);
    conn.flush().ok();
    Ok(())
}

fn render_and_present(conn: &x11rb::rust_connection::RustConnection, win: x11rb::protocol::xproto::Window, gc: x11rb::protocol::xproto::Gcontext, items: &[AnnotationItem], w: u16, h: u16) {
    if let Some(pixmap) = render_annotations_to_pixmap(items, w as u32, h as u32) {
        let mut bgra = Vec::with_capacity((w as usize * h as usize * 4));
        for c in pixmap.data().chunks_exact(4) { bgra.push(c[2]); bgra.push(c[1]); bgra.push(c[0]); bgra.push(c[3]); }
        let _ = x11rb::protocol::xproto::put_image(conn, x11rb::protocol::xproto::ImageFormat::Z_PIXMAP, win, gc, w, h, 0,0,0,32,&bgra);
        let _ = conn.flush();
    }
}

fn render_annotations_to_pixmap(items: &[AnnotationItem], w: u32, h: u32) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(w, h)?;
    let font = inter(true);
    for item in items {
        match item {
            AnnotationItem::Box { x, y, width, height, color, label, fill_alpha } => {
                let col = parse_color_str(color.as_deref().unwrap_or("cyan"));
                let alpha = fill_alpha.unwrap_or(28);
                // Manual rect path to avoid Rect::from_xywh Option handling differences across tiny-skia versions
                let mut pb = PathBuilder::new();
                pb.move_to(*x as f32, *y as f32);
                pb.line_to((*x + *width) as f32, *y as f32);
                pb.line_to((*x + *width) as f32, (*y + *height) as f32);
                pb.line_to(*x as f32, (*y + *height) as f32);
                pb.close();
                if let Some(rect) = pb.finish() {
                    let mut fill = Paint::default(); fill.set_color(Color::from_rgba8(col.0, col.1, col.2, alpha)); fill.anti_alias = true;
                    pixmap.fill_path(&rect, &fill, FillRule::Winding, Transform::identity(), None);
                    let mut stroke = Paint::default(); stroke.set_color(Color::from_rgba8(col.0, col.1, col.2, 220)); stroke.anti_alias = true;
                    pixmap.stroke_path(&rect, &stroke, &Stroke { width: 2.0, ..Stroke::default() }, Transform::identity(), None);
                }
                if let Some(lbl) = label { if !lbl.trim().is_empty() { draw_label(&mut pixmap, *x, *y - 8, lbl, font); } }
            }
            AnnotationItem::Circle { cx, cy, rx, ry, color, label, .. } => {
                let col = parse_color_str(color.as_deref().unwrap_or("cyan"));
                let ry = ry.unwrap_or(*rx);
                if let Some(circle) = PathBuilder::from_circle(*cx as f32, *cy as f32, *rx as f32) {
                    // Approximate ellipse via circle + scale? Use circle for now, ry ignored for simplicity
                    let mut stroke = Paint::default(); stroke.set_color(Color::from_rgba8(col.0, col.1, col.2, 220)); stroke.anti_alias = true;
                    pixmap.stroke_path(&circle, &stroke, &Stroke { width: 2.0, ..Stroke::default() }, Transform::identity(), None);
                    let mut fill = Paint::default(); fill.set_color(Color::from_rgba8(col.0, col.1, col.2, 22)); fill.anti_alias = true;
                    pixmap.fill_path(&circle, &fill, FillRule::Winding, Transform::identity(), None);
                    let _ = ry;
                }
                if let Some(lbl) = label { draw_label(&mut pixmap, *cx, *cy, lbl, font); }
            }
            AnnotationItem::Arrow { from_x, from_y, to_x, to_y, color, label } => {
                let col = parse_color_str(color.as_deref().unwrap_or("red"));
                let mut pb = PathBuilder::new();
                pb.move_to(*from_x as f32, *from_y as f32);
                pb.line_to(*to_x as f32, *to_y as f32);
                if let Some(p) = pb.finish() {
                    let mut paint = Paint::default(); paint.set_color(Color::from_rgba8(col.0, col.1, col.2, 255)); paint.anti_alias = true;
                    pixmap.stroke_path(&p, &paint, &Stroke { width: 3.0, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() }, Transform::identity(), None);
                    // Arrow head
                    let angle = ((*to_y - *from_y) as f64).atan2((*to_x - *from_x) as f64);
                    let len = 14.0;
                    let a1 = angle + std::f64::consts::PI - 0.38;
                    let a2 = angle + std::f64::consts::PI + 0.38;
                    let mut hb = PathBuilder::new();
                    hb.move_to(*to_x as f32, *to_y as f32);
                    hb.line_to((*to_x as f64 + len * a1.cos()) as f32, (*to_y as f64 + len * a1.sin()) as f32);
                    hb.move_to(*to_x as f32, *to_y as f32);
                    hb.line_to((*to_x as f64 + len * a2.cos()) as f32, (*to_y as f64 + len * a2.sin()) as f32);
                    if let Some(hp) = hb.finish() { pixmap.stroke_path(&hp, &paint, &Stroke { width: 3.0, ..Stroke::default() }, Transform::identity(), None); }
                }
                if let Some(lbl) = label { draw_label(&mut pixmap, *to_x + 6, *to_y + 6, lbl, font); }
            }
            AnnotationItem::Line { points, color, width } => {
                let col = parse_color_str(color.as_deref().unwrap_or("yellow"));
                if points.len() >= 2 {
                    let mut pb = PathBuilder::new();
                    pb.move_to(points[0].0 as f32, points[0].1 as f32);
                    for (x,y) in points.iter().skip(1) { pb.line_to(*x as f32, *y as f32); }
                    if let Some(p) = pb.finish() {
                        let mut paint = Paint::default(); paint.set_color(Color::from_rgba8(col.0, col.1, col.2, 255)); paint.anti_alias = true;
                        pixmap.stroke_path(&p, &paint, &Stroke { width: width.unwrap_or(2.5), line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() }, Transform::identity(), None);
                    }
                }
            }
            AnnotationItem::Label { x, y, text, color } => {
                let col = parse_color_str(color.as_deref().unwrap_or("white"));
                draw_label(&mut pixmap, *x, *y, text, font);
                let _ = col;
            }
        }
    }
    Some(pixmap)
}

fn draw_label(pixmap: &mut Pixmap, x: i32, y: i32, text: &str, font: Option<&Font>) {
    if let Some(f) = font {
        let pill_w = measure_text(text, 13.0, Some(f)) + 14.0;
        {
            let mut pb = PathBuilder::new();
            pb.move_to(x as f32 - 4.0, y as f32 - 14.0);
            pb.line_to(x as f32 - 4.0 + pill_w, y as f32 - 14.0);
            pb.line_to(x as f32 - 4.0 + pill_w, y as f32 + 4.0);
            pb.line_to(x as f32 - 4.0, y as f32 + 4.0);
            pb.close();
            if let Some(rect) = pb.finish() {
                let mut bg = Paint::default(); bg.set_color(Color::from_rgba8(20,20,20,210)); bg.anti_alias = true;
                pixmap.fill_path(&rect, &bg, FillRule::Winding, Transform::identity(), None);
            }
        }
        draw_text_premul(pixmap, f, text, 13.0, x, y, (255,255,255));
    }
}

fn parse_color_str(s: &str) -> (u8,u8,u8) {
    match s.trim().to_ascii_lowercase().as_str() {
        "red" => (255, 60, 60), "green" => (60, 220, 60), "blue" => (60, 120, 255),
        "yellow" => (255, 230, 0), "cyan" => (0, 210, 255), "magenta" => (255, 60, 255),
        "orange" => (255, 160, 0), "white" => (255,255,255), "black" => (0,0,0),
        _ => (0,210,255),
    }
}

fn create_annotate_window() -> Result<(x11rb::rust_connection::RustConnection, usize, x11rb::protocol::xproto::Window, x11rb::protocol::xproto::Gcontext, u16, u16)> {
    let (conn, screen_num) = x11rb::connect(None).context("X11 connect")?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;
    let w = screen.width_in_pixels;
    let h = screen.height_in_pixels;
    let (visual, depth) = find_argb_visual(&conn, screen_num).ok_or_else(|| anyhow!("no ARGB visual"))?;
    let colormap = conn.generate_id()?;
    x11rb::protocol::xproto::create_colormap(&conn, x11rb::protocol::xproto::ColormapAlloc::NONE, colormap, root, visual)?;
    let win = conn.generate_id()?;
    let aux = x11rb::protocol::xproto::CreateWindowAux::new().background_pixel(0).border_pixel(0).colormap(colormap).override_redirect(1)
        .event_mask(x11rb::protocol::xproto::EventMask::EXPOSURE);
    x11rb::protocol::xproto::create_window(&conn, depth, win, root, 0,0,w,h,0, x11rb::protocol::xproto::WindowClass::INPUT_OUTPUT, visual, &aux)?.check()?;
    let gc = conn.generate_id()?;
    x11rb::protocol::xproto::create_gc(&conn, gc, win, &x11rb::protocol::xproto::CreateGCAux::new())?;
    conn.flush()?;
    Ok((conn, screen_num, win, gc, w, h))
}
fn find_argb_visual(conn: &x11rb::rust_connection::RustConnection, screen_num: usize) -> Option<(u32,u8)> {
    let screen = &conn.setup().roots[screen_num];
    for depth in &screen.allowed_depths { if depth.depth==32 { for vis in &depth.visuals { if vis.class==x11rb::protocol::xproto::VisualClass::TRUE_COLOR { return Some((vis.visual_id,32)); } } } }
    None
}
fn set_click_through(conn: &x11rb::rust_connection::RustConnection, win: x11rb::protocol::xproto::Window) -> Result<()> {
    use x11rb::protocol::xfixes;
    let region = conn.generate_id()?;
    xfixes::create_region(conn, region, &[])?;
    xfixes::set_window_shape_region(conn, win, x11rb::protocol::shape::SK::INPUT, 0,0, region)?;
    xfixes::destroy_region(conn, region)?;
    conn.flush()?; Ok(())
}
