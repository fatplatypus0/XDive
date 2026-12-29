use crate::screenshot::capture_scaled_bgra;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;
use anyhow::{anyhow, Result};
use std::time::{Duration, Instant};

pub const CV_W: usize = 96;
pub const CV_H: usize = 54;
pub const TILE_COLS: usize = 8;
pub const TILE_ROWS: usize = 6;
pub const TOTAL_TILES: usize = TILE_COLS * TILE_ROWS;

#[derive(Debug, Clone)]
pub struct LumaFrame {
    pub hwnd: isize,
    pub bounds: (i32, i32, i32, i32),
    pub region: Option<(i32, i32, i32, i32)>,
    pub luma: Vec<u8>,
    pub edges: Vec<u8>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FrameDelta {
    pub global_mad: f32,
    pub edge_mad: f32,
    pub changed_tiles: usize,
    pub max_tile_mad: f32,
    pub window_switched: bool,
}

impl FrameDelta {
    pub fn is_visual_change(&self) -> bool {
        self.window_switched || self.changed_tiles >= 2 || self.global_mad >= 3.2 || self.edge_mad >= 4.0 || self.max_tile_mad >= 14.0
    }
    pub fn is_settled(&self) -> bool {
        !self.window_switched && self.changed_tiles == 0 && self.global_mad < 1.8 && self.edge_mad < 2.2
    }
}

#[derive(Debug, Clone)]
pub struct CvTransitionReport {
    pub changed: bool,
    pub settled: bool,
    pub onset_ms: Option<u64>,
    pub total_ms: u64,
    pub changed_tiles: usize,
    pub global_mad: f32,
    pub window_switched: bool,
    pub frames_sampled: usize,
}

impl CvTransitionReport {
    pub fn summary_tag(&self) -> String {
        if self.changed {
            let win_note = if self.window_switched { ", window switched" } else { "" };
            let settle_note = if self.settled { "settled" } else { "updating" };
            format!("[CV: screen changed ({}/{} tiles{}, onset {}ms, {} in {}ms)]", self.changed_tiles, TOTAL_TILES, win_note, self.onset_ms.unwrap_or(self.total_ms), settle_note, self.total_ms)
        } else {
            format!("[CV: no visual screen change in {}ms]", self.total_ms)
        }
    }
}

impl LumaFrame {
    pub fn from_bgra(hwnd: isize, bounds: (i32, i32, i32, i32), bgra: &[u8]) -> Result<Self> {
        let pixels = CV_W * CV_H;
        if bgra.len() < pixels * 4 { return Err(anyhow!("BGRA buffer too small for CV frame: {} < {}", bgra.len(), pixels * 4)); }
        let mut luma = vec![0u8; pixels];
        for (i, px) in bgra.chunks_exact(4).take(pixels).enumerate() {
            luma[i] = ((77u32 * px[2] as u32 + 150u32 * px[1] as u32 + 29u32 * px[0] as u32) >> 8) as u8;
        }
        let edges = compute_edge_map(&luma);
        Ok(Self { hwnd, bounds, region: None, luma, edges })
    }
    pub fn from_luma(hwnd: isize, bounds: (i32, i32, i32, i32), luma: Vec<u8>) -> Self {
        let edges = compute_edge_map(&luma);
        Self { hwnd, bounds, region: None, luma, edges }
    }
    pub fn diff(&self, other: &LumaFrame) -> FrameDelta {
        let window_switched = self.hwnd != 0 && other.hwnd != 0 && self.hwnd != other.hwnd;
        let tile_w = CV_W / TILE_COLS; let tile_h = CV_H / TILE_ROWS; let tile_pixels = (tile_w * tile_h) as f32;
        let mut total_luma_diff = 0u64; let mut total_edge_diff = 0u64; let mut changed_tiles = 0usize; let mut max_tile_mad = 0.0f32;
        for tr in 0..TILE_ROWS { let y0 = tr * tile_h; for tc in 0..TILE_COLS { let x0 = tc * tile_w; let mut t_luma = 0u32; let mut t_edge = 0u32; for y in y0..(y0+tile_h) { let row_off = y*CV_W + x0; for x in 0..tile_w { let idx = row_off + x; t_luma += self.luma[idx].abs_diff(other.luma[idx]) as u32; t_edge += self.edges[idx].abs_diff(other.edges[idx]) as u32; } } total_luma_diff += t_luma as u64; total_edge_diff += t_edge as u64; let tile_luma_mad = t_luma as f32 / tile_pixels; let tile_edge_mad = t_edge as f32 / tile_pixels; if tile_luma_mad > max_tile_mad { max_tile_mad = tile_luma_mad; } if tile_luma_mad >= 7.0 || tile_edge_mad >= 9.0 { changed_tiles += 1; } } }
        let total_px = (CV_W * CV_H) as f32;
        FrameDelta { global_mad: total_luma_diff as f32 / total_px, edge_mad: total_edge_diff as f32 / total_px, changed_tiles, max_tile_mad, window_switched }
    }
}

fn compute_edge_map(luma: &[u8]) -> Vec<u8> {
    let mut edges = vec![0u8; CV_W * CV_H];
    for y in 1..(CV_H - 1) { let row = y*CV_W; let up = (y-1)*CV_W; let dn=(y+1)*CV_W; for x in 1..(CV_W-1) { let dx = luma[row+x+1].abs_diff(luma[row+x-1]) as u16; let dy = luma[dn+x].abs_diff(luma[up+x]) as u16; edges[row+x] = ((dx+dy)>>1).min(255) as u8; } }
    edges
}

pub fn capture_cv_frame(prefer_hwnd: Option<isize>) -> Result<LumaFrame> { capture_cv_region(prefer_hwnd, None) }

pub fn capture_cv_region(prefer_hwnd: Option<isize>, region: Option<(i32,i32,i32,i32)>) -> Result<LumaFrame> {
    if let Some((left, top, width, height)) = region.filter(|(_,_,w,h)| *w>=24 && *h>=24) {
        let fg_raw = foreground_xid().unwrap_or(prefer_hwnd.unwrap_or(0));
        let bgra = capture_scaled_bgra(None, left, top, width, height, CV_W as i32, CV_H as i32)?;
        let mut frame = LumaFrame::from_bgra(fg_raw, (left, top, width, height), &bgra)?;
        frame.region = Some((left, top, width, height));
        return Ok(frame);
    }
    let (xid, left, top, width, height) = foreground_rect_x11().unwrap_or((None, 0,0,1920,1080));
    let hwnd_raw = xid.map(|x| x as isize).unwrap_or(prefer_hwnd.unwrap_or(0));
    let bgra = capture_scaled_bgra(xid, left, top, width, height, CV_W as i32, CV_H as i32)?;
    LumaFrame::from_bgra(hwnd_raw, (left, top, width, height), &bgra)
}

fn foreground_xid() -> Option<isize> {
    let (conn, _) = x11rb::connect(None).ok()?;
    let screen = &conn.setup().roots[0];
    let atom = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW").ok()?.reply().ok()?.atom;
    let reply = x11rb::protocol::xproto::get_property(&conn, false, screen.root, atom, x11rb::protocol::xproto::AtomEnum::WINDOW, 0,1).ok()?.reply().ok()?;
    if reply.value_len==1 && reply.value.len()>=4 { let xid = u32::from_ne_bytes(reply.value[0..4].try_into().ok()?); if xid!=0 { return Some(xid as isize); } }
    None
}
fn foreground_rect_x11() -> Option<(Option<u32>, i32,i32,i32,i32)> {
    let (conn, _) = x11rb::connect(None).ok()?;
    let screen = &conn.setup().roots[0];
    let atom = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW").ok()?.reply().ok()?.atom;
    let reply = x11rb::protocol::xproto::get_property(&conn, false, screen.root, atom, x11rb::protocol::xproto::AtomEnum::WINDOW, 0,1).ok()?.reply().ok()?;
    if reply.value_len==1 && reply.value.len()>=4 {
        let xid = u32::from_ne_bytes(reply.value[0..4].try_into().ok()?);
        if xid!=0 {
            if let Ok(geom)= x11rb::protocol::xproto::get_geometry(&conn, xid).ok()?.reply() {
                if let Ok(trans)= x11rb::protocol::xproto::translate_coordinates(&conn, xid, screen.root, geom.x, geom.y).ok()?.reply() {
                    return Some((Some(xid), trans.dst_x as i32, trans.dst_y as i32, geom.width as i32, geom.height as i32));
                }
            }
        }
    }
    None
}

pub fn wait_for_visual_transition(baseline: &LumaFrame, onset_timeout_ms: u64, settle_timeout_ms: u64, poll_ms: u64) -> CvTransitionReport {
    wait_for_visual_transition_cancellable(baseline, onset_timeout_ms, settle_timeout_ms, poll_ms, || false)
}
pub fn wait_for_visual_transition_cancellable<F: Fn()->bool>(baseline: &LumaFrame, onset_timeout_ms: u64, settle_timeout_ms: u64, poll_ms: u64, is_cancelled: F) -> CvTransitionReport {
    let started = Instant::now();
    let poll = Duration::from_millis(poll_ms.clamp(16,200));
    let onset_limit = Duration::from_millis(onset_timeout_ms);
    let total_limit = Duration::from_millis(onset_timeout_ms + settle_timeout_ms);
    let mut prev = baseline.clone();
    let mut onset_ms: Option<u64>=None;
    let mut best_tiles=0usize; let mut best_mad=0.0f32; let mut window_switched=false; let mut frames_sampled=0usize; let mut quiet_ticks=0usize;
    loop {
        if is_cancelled() { break; }
        std::thread::sleep(poll);
        if is_cancelled() { break; }
        let elapsed = started.elapsed();
        let frame_t0 = Instant::now();
        let Ok(cur) = capture_cv_region(Some(baseline.hwnd), baseline.region) else { break; };
        let frame_ms = frame_t0.elapsed().as_millis() as u64;
        frames_sampled+=1;
        let vs_base = cur.diff(baseline);
        let vs_prev = cur.diff(&prev);
        if vs_base.changed_tiles > best_tiles { best_tiles = vs_base.changed_tiles; }
        if vs_base.global_mad > best_mad { best_mad = vs_base.global_mad; }
        window_switched |= vs_base.window_switched;
        if frame_ms > 120 && onset_timeout_ms <= 1200 {
            let changed = vs_base.is_visual_change();
            return CvTransitionReport { changed, settled:true, onset_ms: changed.then_some(elapsed.as_millis() as u64), total_ms: elapsed.as_millis() as u64, changed_tiles: best_tiles, global_mad: best_mad, window_switched, frames_sampled };
        }
        if onset_ms.is_none() {
            if vs_base.is_visual_change() { onset_ms = Some(elapsed.as_millis() as u64); }
            else if elapsed >= onset_limit {
                return CvTransitionReport { changed:false, settled:true, onset_ms:None, total_ms: elapsed.as_millis() as u64, changed_tiles: best_tiles, global_mad: best_mad, window_switched, frames_sampled };
            } else { prev = cur; continue; }
        }
        if vs_prev.is_settled() { quiet_ticks+=1; if quiet_ticks>=2 { return CvTransitionReport { changed:true, settled:true, onset_ms, total_ms: elapsed.as_millis() as u64, changed_tiles: best_tiles, global_mad: best_mad, window_switched, frames_sampled }; } } else { quiet_ticks=0; }
        if elapsed >= total_limit { return CvTransitionReport { changed:true, settled:false, onset_ms, total_ms: elapsed.as_millis() as u64, changed_tiles: best_tiles, global_mad: best_mad, window_switched, frames_sampled }; }
        prev = cur;
    }
    CvTransitionReport { changed: onset_ms.is_some(), settled:false, onset_ms, total_ms: started.elapsed().as_millis() as u64, changed_tiles: best_tiles, global_mad: best_mad, window_switched, frames_sampled }
}
