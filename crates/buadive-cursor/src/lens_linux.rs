use crate::annotate::{clear_screen_annotations, show_screen_annotations, AnnotationItem};
use crate::screenshot::{capture_screenshot, ScreenResolution, ScreenshotResult, ScreenshotScope};
use anyhow::{anyhow, Result};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

static NEXT_LENS_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LensMode {
    #[default]
    ShowMe,
    AssistMe,
    DoIt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LensGesture {
    Point { x: i32, y: i32 },
    Circle { cx: i32, cy: i32, rx: i32, ry: i32, bounds: (i32, i32, i32, i32) },
    Box { left: i32, top: i32, right: i32, bottom: i32 },
    Arrow { from: (i32, i32), to: (i32, i32) },
    MultiSelect { regions: Vec<LensGesture> },
}

impl LensGesture {
    pub fn physical_bounds(&self) -> (i32, i32, i32, i32) {
        match self {
            LensGesture::Point { x, y } => (*x - 16, *y - 16, *x + 16, *y + 16),
            LensGesture::Circle { bounds, .. } => *bounds,
            LensGesture::Box { left, top, right, bottom } => (*left, *top, *right, *bottom),
            LensGesture::Arrow { from, to } => (from.0.min(to.0)-16, from.1.min(to.1)-16, from.0.max(to.0)+16, from.1.max(to.1)+16),
            LensGesture::MultiSelect { regions } => {
                let mut l=i32::MAX; let mut t=i32::MAX; let mut r=i32::MIN; let mut b=i32::MIN;
                for g in regions { let (gl,gt,gr,gb)=g.physical_bounds(); l=l.min(gl); t=t.min(gt); r=r.max(gr); b=b.max(gb); }
                (l,t,r,b)
            }
        }
    }
    pub fn anchor_point(&self) -> (i32,i32) {
        match self {
            LensGesture::Point { x, y } => (*x,*y),
            LensGesture::Circle { cx, cy, .. } => (*cx,*cy),
            LensGesture::Box { left, top, right, bottom } => ((*left+*right)/2, (*top+*bottom)/2),
            LensGesture::Arrow { to, .. } => *to,
            LensGesture::MultiSelect { regions } => regions.first().map(|g| g.anchor_point()).unwrap_or((0,0)),
        }
    }
    pub fn to_preview_annotations(&self, color: &str) -> Vec<AnnotationItem> {
        match self {
            LensGesture::Point { x, y } => vec![AnnotationItem::Circle { cx:*x, cy:*y, rx:18, ry: Some(18), color: Some(color.into()), label: None }],
            LensGesture::Circle { cx, cy, rx, ry, .. } => vec![AnnotationItem::Circle { cx:*cx, cy:*cy, rx:*rx, ry: *ry, color: Some(color.into()), label: None }],
            LensGesture::Box { left, top, right, bottom } => vec![AnnotationItem::Box { x:*left, y:*top, width:right-left, height:bottom-top, color: Some(color.into()), label: None, fill_alpha: Some(40) }],
            LensGesture::Arrow { from, to } => vec![AnnotationItem::Arrow { from_x:from.0, from_y:from.1, to_x:to.0, to_y:to.1, color: Some(color.into()), label: None }],
            LensGesture::MultiSelect { regions } => regions.iter().flat_map(|g| g.to_preview_annotations(color)).collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MonitorBinding {
    pub left: i32, pub top: i32, pub right: i32, pub bottom: i32,
    pub dpi_scale: f32,
}

impl MonitorBinding {
    pub fn from_physical_point(x: i32, y: i32) -> Self {
        // Phase 1 stub: try X11 xinerama, fallback to 1920x1080 @ 96dpi
        if let Ok((conn, screen_num)) = x11rb::connect(None) {
            let screen = &conn.setup().roots[screen_num];
            // Try Xinerama query screens
            if let Ok(reply) = x11rb::protocol::xinerama::query_screens(&conn).and_then(|c| Ok(c.reply().ok())).unwrap_or(None).map(|r| r).or::<Option<()>>(None) {
                // If available, find screen containing point
                // For now, just use primary
                let _ = (x,y, &screen);
            }
            // Try RandR get_screen_resources + get_monitors
            // Fallback uses screen size
            let w = screen.width_in_pixels as i32;
            let h = screen.height_in_pixels as i32;
            // Try to get accurate monitor via XRandR primary?
            let dpi_scale = x11_dpi_scale().unwrap_or(1.0);
            return Self { left: 0, top: 0, right: w, bottom: h, dpi_scale };
        }
        Self { left: 0, top: 0, right: 1920, bottom: 1080, dpi_scale: 1.0 }
    }
    pub fn to_logical(&self, x: i32, y: i32) -> (i32,i32) { ((x as f32 / self.dpi_scale).round() as i32, (y as f32 / self.dpi_scale).round() as i32) }
    pub fn from_logical(&self, x: i32, y: i32) -> (i32,i32) { ((x as f32 * self.dpi_scale).round() as i32, (y as f32 * self.dpi_scale).round() as i32) }
}

fn x11_dpi_scale() -> Option<f32> {
    // Try Xft.dpi via xrdb or X resource, else 96
    if let Ok(out) = std::process::Command::new("xrdb").arg("-query").output() {
        let s = String::from_utf8_lossy(&out.stdout);
        for line in s.lines() {
            if line.starts_with("Xft.dpi:") { if let Some(v) = line.split(':').nth(1) { if let Ok(dpi) = v.trim().parse::<f32>() { return Some(dpi/96.0); } } }
        }
    }
    // Fallback via xrandr dpi? Use 96
    None
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LensSelection {
    pub id: u64,
    pub mode: LensMode,
    pub gesture: LensGesture,
    pub window: isize,
    pub monitor: MonitorBinding,
    pub bounds: (i32,i32,i32,i32),
    pub hwnd_title: String,
    pub screen_revision: u64,
}

impl LensSelection {
    pub fn build(mode: LensMode, gesture: LensGesture, window: isize, title: &str, rect: (i32,i32,i32,i32), revision: u64) -> Self {
        let (ax, ay) = gesture.anchor_point();
        let monitor = MonitorBinding::from_physical_point(ax, ay);
        Self { id: NEXT_LENS_ID.fetch_add(1, Ordering::Relaxed), mode, gesture, window, monitor, bounds: rect, hwnd_title: title.to_string(), screen_revision: revision }
    }
    pub fn is_still_valid(&self, current_hwnd: isize) -> bool { self.window == 0 || current_hwnd == self.window || current_hwnd == 0 }
    pub fn show_preview(&self) -> Result<()> {
        let ann = self.gesture.to_preview_annotations("cyan");
        show_screen_annotations(ann, 0, false)?;
        Ok(())
    }
    pub fn capture_crop_hiding_overlay(&self) -> Result<ScreenshotResult> {
        clear_screen_annotations().ok();
        std::thread::sleep(Duration::from_millis(80));
        let (l,t,r,b) = self.bounds;
        let res = capture_screenshot(ScreenResolution::P360, ScreenshotScope::Region { left:l, top:t, width:r-l, bottom:b-t }, &[]);
        // Re-show preview after capture
        let _ = self.show_preview();
        res
    }
}

pub fn classify_lens_stroke(points: &[(i32,i32)]) -> Option<LensGesture> {
    if points.len() < 3 { return None; }
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (i32::MAX,i32::MAX,i32::MIN,i32::MIN);
    for (x,y) in points { min_x=min_x.min(*x); min_y=min_y.min(*y); max_x=max_x.max(*x); max_y=max_y.max(*y); }
    let w = max_x - min_x; let h = max_y - min_y;
    if w < 16 && h < 16 { return Some(LensGesture::Point { x: points[0].0, y: points[0].1 }); }
    // Simple circle vs box heuristic: check circularity
    let cx = (min_x+max_x)/2; let cy=(min_y+max_y)/2; let avg_r = (w+h)/4;
    let mut circular = true;
    for (x,y) in points { let d = ((x-cx)*(x-cx)+(y-cy)*(y-cy)) as f64; let r = (avg_r*avg_r) as f64; if (d - r).abs() > r*0.6 { circular=false; break; } }
    if circular && avg_r > 12 { return Some(LensGesture::Circle { cx, cy, rx: w/2, ry: Some(h/2), bounds: (min_x, min_y, max_x, max_y) }); }
    if w>24 && h>24 { return Some(LensGesture::Box { left:min_x, top:min_y, right:max_x, bottom:max_y }); }
    None
}

#[derive(Debug, Default)]
pub struct DiveLensStore {
    active: Arc<RwLock<Option<LensSelection>>>,
}
impl DiveLensStore {
    pub fn new() -> Self { Self { active: Arc::new(RwLock::new(None)) } }
    pub fn set(&self, selection: LensSelection) { *self.active.write() = Some(selection); }
    pub fn append_gesture(&self, gesture: LensGesture, mode: LensMode, screen_revision: u64) -> LensSelection {
        let win = x11_foreground_window().unwrap_or(0);
        let rect = x11_window_rect(win).unwrap_or((0,0,1920,1080));
        let sel = LensSelection::build(mode, gesture, win, "", rect, screen_revision);
        *self.active.write() = Some(sel.clone());
        sel
    }
    pub fn current(&self) -> Option<LensSelection> { self.active.read().clone() }
    pub fn clear(&self) { *self.active.write() = None; clear_screen_annotations().ok(); }
}

fn x11_foreground_window() -> Option<isize> {
    let (conn, _) = x11rb::connect(None).ok()?;
    let screen = &conn.setup().roots[0];
    let atom = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW").ok()?.reply().ok()?.atom;
    let reply = x11rb::protocol::xproto::get_property(&conn, false, screen.root, atom, x11rb::protocol::xproto::AtomEnum::WINDOW, 0,1).ok()?.reply().ok()?;
    if reply.value_len==1 && reply.value.len()>=4 { let xid = u32::from_ne_bytes(reply.value[0..4].try_into().ok()?); if xid!=0 { return Some(xid as isize); } }
    None
}
fn x11_window_rect(hwnd: isize) -> Option<(i32,i32,i32,i32)> {
    if hwnd==0 { return None; }
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let screen = &conn.setup().roots[screen_num];
    let geom = x11rb::protocol::xproto::get_geometry(&conn, hwnd as u32).ok()?.reply().ok()?;
    let trans = x11rb::protocol::xproto::translate_coordinates(&conn, hwnd as u32, screen.root, geom.x, geom.y).ok()?.reply().ok()?;
    Some((trans.dst_x as i32, trans.dst_y as i32, trans.dst_x as i32 + geom.width as i32, trans.dst_y as i32 + geom.height as i32))
}
