// Linux X11 annotate overlay — Phase 1 stub (real ARGB window in Phase 4).
#[allow(unused_parens)]
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::sync::{mpsc, OnceLock};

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
            AnnotationItem::Box { x, y, width, height, .. } => (*x, *y, x+width, y+height),
            AnnotationItem::Circle { cx, cy, rx, ry, .. } => { let ry = ry.unwrap_or(*rx); (cx-rx, cy-ry, cx+rx, cy+ry) },
            AnnotationItem::Arrow { from_x, from_y, to_x, to_y, .. } => (from_x.min(*to_x), from_y.min(*to_y), from_x.max(*to_x), from_y.max(*to_y)),
            AnnotationItem::Line { points, .. } => {
                let mut l=i32::MAX; let mut t=i32::MAX; let mut r=i32::MIN; let mut b=i32::MIN;
                for (x,y) in points { l=l.min(*x); t=t.min(*y); r=r.max(*x); b=b.max(*y); }
                (l,t,r,b)
            }
            AnnotationItem::Label { x, y, .. } => (*x-10, *y-10, x+120, y+18),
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
        // Headless stub: just log annotations, no X11 window yet. Phase 4 will create 32-bit ARGB.
        let mut current: Vec<AnnotationItem> = Vec::new();
        for cmd in rx {
            match cmd {
                AnnotateCmd::Show { items, duration_ms: _, append } => {
                    if !append { current.clear(); }
                    current.extend(items);
                    tracing::info!("Annotations ({} items) — Phase 1 headless, X11 overlay stub", current.len());
                }
                AnnotateCmd::Clear => { current.clear(); }
            }
        }
    }).ok();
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

pub fn preview(_items: &[AnnotationItem]) -> Vec<u8> { Vec::new() }
