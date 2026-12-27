// Linux X11 backend — Phase 1 stub (proper MIT-SHM + XGetImage impl in Phase 4).
// Keeps types identical to Windows so `buadive-agent` stays platform-agnostic.
use anyhow::{anyhow, Context, Result};
use base64::Engine;
use image::{ImageBuffer, Rgb, Rgba};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenResolution {
    P96,
    P144,
    P240,
    P360,
    P480,
    P720,
}

impl ScreenResolution {
    pub fn from_str_loose(s: &str) -> Self {
        let low = s.trim().to_ascii_lowercase();
        let digits: String = low.chars().filter(|c| c.is_ascii_digit()).collect();
        if let Ok(h) = digits.parse::<u32>() {
            return match h {
                0..=110 => ScreenResolution::P96,
                111..=180 => ScreenResolution::P144,
                181..=290 => ScreenResolution::P240,
                291..=410 => ScreenResolution::P360,
                411..=580 => ScreenResolution::P480,
                _ => ScreenResolution::P720,
            };
        }
        match low.as_str() {
            "tiny" | "micro" | "lowest" => ScreenResolution::P96,
            "low" | "fast" | "ultra_fast" => ScreenResolution::P144,
            "small" => ScreenResolution::P240,
            "medium" | "med" => ScreenResolution::P360,
            "hd" | "high" => ScreenResolution::P720,
            _ => ScreenResolution::P240,
        }
    }

    pub fn max_dims(&self) -> (u32, u32) {
        match self {
            ScreenResolution::P96 => (170, 96),
            ScreenResolution::P144 => (256, 144),
            ScreenResolution::P240 => (426, 240),
            ScreenResolution::P360 => (640, 360),
            ScreenResolution::P480 => (854, 480),
            ScreenResolution::P720 => (1280, 720),
        }
    }

    pub fn jpeg_quality(&self) -> u8 {
        match self {
            ScreenResolution::P96 => 64,
            ScreenResolution::P144 => 68,
            ScreenResolution::P240 => 72,
            ScreenResolution::P360 => 75,
            ScreenResolution::P480 => 78,
            ScreenResolution::P720 => 84,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            ScreenResolution::P96 => "96p",
            ScreenResolution::P144 => "144p",
            ScreenResolution::P240 => "240p",
            ScreenResolution::P360 => "360p",
            ScreenResolution::P480 => "480p",
            ScreenResolution::P720 => "720p",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenshotScope {
    Screen,
    Window,
    Region { left: i32, top: i32, width: i32, height: i32 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnippetResult {
    pub screenshot: ScreenshotResult,
    pub copied_to_clipboard: bool,
    pub saved_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenshotResult {
    pub mime_type: String,
    pub base64_data: String,
    pub resolution: String,
    pub img_width: u32,
    pub img_height: u32,
    pub orig_left: i32,
    pub orig_top: i32,
    pub orig_width: i32,
    pub orig_height: i32,
    pub size_bytes: usize,
}

fn fit_dimensions(orig_w: u32, orig_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if orig_w == 0 || orig_h == 0 {
        return (1, 1);
    }
    if orig_w <= max_w && orig_h <= max_h {
        return (orig_w, orig_h);
    }
    let scale = (max_w as f64 / orig_w as f64).min(max_h as f64 / orig_h as f64);
    let out_w = ((orig_w as f64 * scale).round() as u32).clamp(1, max_w);
    let out_h = ((orig_h as f64 * scale).round() as u32).clamp(1, max_h);
    (out_w, out_h)
}

// Linux resolve_scope_bounds via x11rb (Phase 4 will use xcb_get_geometry + _NET_ACTIVE_WINDOW).
// Phase 1 stub: fallback to virtual screen size via X11 or 1920x1080.
fn resolve_scope_bounds(scope: ScreenshotScope) -> (Option<u32>, i32, i32, i32, i32) {
    match scope {
        ScreenshotScope::Window => {
            // Try _NET_ACTIVE_WINDOW via x11rb; fallback to Screen
            if let Ok((conn, _)) = x11rb::connect(None) {
                if let Ok(root) = conn.setup().roots.first().map(|s| s.root).ok_or_else(|| anyhow!("no root")) {
                    // EWMH: _NET_ACTIVE_WINDOW
                    let active = (|| -> Result<u32> {
                        let atom_active = conn.intern_atom(false, b"_NET_ACTIVE_WINDOW")?.reply()?.atom;
                        let reply = x11rb::protocol::xproto::get_property(
                            &conn, false, root, atom_active,
                            x11rb::protocol::xproto::AtomEnum::WINDOW, 0, 1,
                        )?.reply()?;
                        if reply.value_len == 1 && reply.value.len() >= 4 {
                            let xid = u32::from_le_bytes(reply.value[0..4].try_into().unwrap());
                            if xid != 0 { return Ok(xid); }
                        }
                        anyhow::bail!("no active window")
                    })();
                    if let Ok(xid) = active {
                        // Get geometry
                        if let Ok(geom) = x11rb::protocol::xproto::get_geometry(&conn, xid)?.reply() {
                            // Translate to root coords
                            if let Ok(trans) = x11rb::protocol::xproto::translate_coordinates(
                                &conn, xid, root, geom.x, geom.y,
                            )?.reply() {
                                if geom.width > 40 && geom.height > 40 {
                                    return (Some(xid), trans.dst_x as i32, trans.dst_y as i32, geom.width as i32, geom.height as i32);
                                }
                            }
                        }
                    }
                }
            }
            // Fallback
            (None, 0, 0, 1920, 1080)
        }
        ScreenshotScope::Screen => {
            if let Ok((conn, _)) = x11rb::connect(None) {
                if let Some(screen) = conn.setup().roots.first() {
                    return (None, 0, 0, screen.width_in_pixels as i32, screen.height_in_pixels as i32);
                }
            }
            (None, 0, 0, 1920, 1080)
        }
        ScreenshotScope::Region { left, top, width, height } => (None, left, top, width.max(1), height.max(1)),
    }
}

pub fn capture_screenshot(
    resolution: ScreenResolution,
    scope: ScreenshotScope,
    annotate_rects: &[(i32, i32, i32, i32)],
) -> Result<ScreenshotResult> {
    let (target_xid, left, top, width, height) = resolve_scope_bounds(scope);

    if width <= 0 || height <= 0 {
        return Err(anyhow!("invalid capture dimensions {}x{}", width, height));
    }

    let (max_w, max_h) = resolution.max_dims();
    let (out_w, out_h) = fit_dimensions(width as u32, height as u32, max_w, max_h);

    let bgra = capture_scaled_bgra(target_xid, left, top, width, height, out_w as i32, out_h as i32)?;

    let mut rgb_bytes = vec![0u8; (out_w * out_h * 3) as usize];
    for (src, dst) in bgra.chunks_exact(4).zip(rgb_bytes.chunks_exact_mut(3)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
    }

    let mut rgb: ImageBuffer<Rgb<u8>, Vec<u8>> =
        ImageBuffer::from_raw(out_w, out_h, rgb_bytes).ok_or_else(|| anyhow!("failed to build RGB image buffer"))?;

    if !annotate_rects.is_empty() {
        let sx = out_w as f64 / width as f64;
        let sy = out_h as f64 / height as f64;
        let cyan = Rgb([0, 210, 255]);
        for &(rl, rt, rr, rb) in annotate_rects.iter().take(40) {
            let x0 = (((rl - left) as f64 * sx).round() as i32).clamp(0, out_w as i32 - 1) as u32;
            let y0 = (((rt - top) as f64 * sy).round() as i32).clamp(0, out_h as i32 - 1) as u32;
            let x1 = (((rr - left) as f64 * sx).round() as i32).clamp(0, out_w as i32 - 1) as u32;
            let y1 = (((rb - top) as f64 * sy).round() as i32).clamp(0, out_h as i32 - 1) as u32;
            if x1 > x0 + 1 && y1 > y0 + 1 {
                for x in x0..=x1 {
                    rgb.put_pixel(x, y0, cyan);
                    rgb.put_pixel(x, y1, cyan);
                }
                for y in y0..=y1 {
                    rgb.put_pixel(x0, y, cyan);
                    rgb.put_pixel(x1, y, cyan);
                }
            }
        }
    }

    let mut buf = Cursor::new(Vec::with_capacity((out_w * out_h / 4).max(4096) as usize));
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, resolution.jpeg_quality());
    enc.encode_image(&rgb)?;

    let bytes = buf.into_inner();
    let size_bytes = bytes.len();
    let base64_data = base64::engine::general_purpose::STANDARD.encode(&bytes);

    Ok(ScreenshotResult {
        mime_type: "image/jpeg".to_string(),
        base64_data,
        resolution: resolution.label().to_string(),
        img_width: out_w,
        img_height: out_h,
        orig_left: left,
        orig_top: top,
        orig_width: width,
        orig_height: height,
        size_bytes,
    })
}

pub fn capture_snippet(
    resolution: ScreenResolution,
    scope: ScreenshotScope,
    copy_to_clipboard: bool,
    save_path: Option<&str>,
) -> Result<SnippetResult> {
    capture_snippet_sized(resolution, scope, copy_to_clipboard, save_path, 1920)
}

pub fn capture_snippet_sized(
    resolution: ScreenResolution,
    scope: ScreenshotScope,
    copy_to_clipboard: bool,
    save_path: Option<&str>,
    max_dim: u32,
) -> Result<SnippetResult> {
    let screenshot = capture_screenshot(resolution, scope, &[])?;
    let mut copied_to_clipboard = false;
    let mut saved_path: Option<String> = None;

    if copy_to_clipboard || save_path.is_some() {
        let (target_xid, left, top, width, height) = resolve_scope_bounds(scope);
        let cap_w = max_dim.clamp(200, 1920);
        let cap_h = ((cap_w as u64 * 9) / 16).max(cap_w as u64 * 3 / 4).min(1080) as u32;
        let (hi_w, hi_h) = fit_dimensions(width as u32, height as u32, cap_w, cap_h.max(cap_w));
        let bgra = capture_scaled_bgra(target_xid, left, top, width, height, hi_w as i32, hi_h as i32)?;
        let mut rgba = vec![0u8; (hi_w * hi_h * 4) as usize];
        for (src, dst) in bgra.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = 255;
        }

        if let Some(raw_path) = save_path.map(str::trim).filter(|s| !s.is_empty()) {
            let path: PathBuf = if raw_path.eq_ignore_ascii_case("auto") {
                let base = dirs::data_dir()
                    .or_else(dirs::config_dir)
                    .unwrap_or_else(|| std::env::temp_dir());
                let dir = base.join("BUADive-Computer").join("snippets");
                let _ = std::fs::create_dir_all(&dir);
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                dir.join(format!("snippet-{ts}.png"))
            } else {
                let p = PathBuf::from(raw_path);
                if let Some(parent) = p.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                p
            };
            let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
                ImageBuffer::from_raw(hi_w, hi_h, rgba.clone()).ok_or_else(|| anyhow!("failed to build snippet PNG buffer"))?;
            img.save(&path).with_context(|| format!("failed to save snippet PNG to {}", path.display()))?;
            saved_path = Some(path.to_string_lossy().to_string());
        }

        if copy_to_clipboard {
            crate::clipboard::clipboard_write_image_rgba(hi_w as usize, hi_h as usize, rgba)?;
            copied_to_clipboard = true;
        }
    }

    Ok(SnippetResult {
        screenshot,
        copied_to_clipboard,
        saved_path,
    })
}

// X11 capture: MIT-SHM fast path + XGetImage fallback. Phase 4 real SHM + software resize.
pub(crate) fn capture_scaled_bgra(
    _target_xid: Option<u32>,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    out_w: i32,
    out_h: i32,
) -> Result<Vec<u8>> {
    // Try SHM fast path first; fallback to plain GetImage on any error (remote display, Xephyr without SHM, etc.)
    let bgra = match try_capture_bgra_shm(left, top, width, height) {
        Ok(v) => v,
        Err(e) => {
            tracing::debug!("SHM capture failed, falling back to XGetImage: {e:#}");
            capture_bgra_via_get_image(left, top, width, height)?
        }
    };

    // Downscale if needed (X11 has no hardware StretchBlt; do software via image crate)
    if width != out_w || height != out_h {
        let mut rgba = Vec::with_capacity(bgra.len());
        for chunk in bgra.chunks_exact(4) {
            rgba.push(chunk[2]); // R
            rgba.push(chunk[1]); // G
            rgba.push(chunk[0]); // B
            rgba.push(chunk[3]); // A
        }
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_raw(width as u32, height as u32, rgba).ok_or_else(|| anyhow!("failed to build capture image"))?;
        // Choose filter based on scale factor: Triangle for downscale > 0.5, else Lanczos3 for quality, Nearest for tiny
        let filter = if width > out_w * 2 { image::imageops::FilterType::Lanczos3 } else { image::imageops::FilterType::Triangle };
        let resized = image::imageops::resize(&img, out_w as u32, out_h as u32, filter);
        let mut out_bgra = Vec::with_capacity((out_w * out_h * 4) as usize);
        for px in resized.pixels() {
            out_bgra.push(px[2]); // B
            out_bgra.push(px[1]); // G
            out_bgra.push(px[0]); // R
            out_bgra.push(255);
        }
        return Ok(out_bgra);
    }
    Ok(bgra)
}

fn capture_bgra_via_get_image(left: i32, top: i32, width: i32, height: i32) -> Result<Vec<u8>> {
    let (conn, screen_num) = x11rb::connect(None).context("X11 connect failed — is DISPLAY set? (Wayland not supported, choose Xorg)")?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;
    use x11rb::protocol::xproto::{get_image, ImageFormat};
    let reply = get_image(&conn, ImageFormat::Z_PIXMAP, root, left as i16, top as i16, width as u16, height as u16, u32::MAX)
        .context("x11 get_image request failed")?
        .reply()
        .context("x11 get_image reply failed")?;
    let mut bgra = Vec::with_capacity((width * height * 4) as usize);
    if reply.data.len() == (width * height * 4) as usize {
        bgra.extend_from_slice(&reply.data);
    } else if reply.data.len() == (width * height * 3) as usize {
        for chunk in reply.data.chunks_exact(3) {
            bgra.extend_from_slice(chunk);
            bgra.push(255);
        }
    } else {
        let expected = (width * height * 4) as usize;
        if reply.data.len() >= expected {
            bgra.extend_from_slice(&reply.data[..expected]);
        } else {
            anyhow::bail!("XGetImage returned unexpected data len {} for {}x{} depth {}", reply.data.len(), width, height, reply.depth);
        }
    }
    Ok(bgra)
}

fn try_capture_bgra_shm(left: i32, top: i32, width: i32, height: i32) -> Result<Vec<u8>> {
    use x11rb::protocol::shm;
    use x11rb::protocol::xproto::ImageFormat;
    let (conn, screen_num) = x11rb::connect(None).context("X11 connect failed")?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;

    // Query SHM extension
    let shm_version = shm::query_version(&conn)?.reply().context("SHM query_version reply failed")?;
    if shm_version.shared_pixmaps == 0 && shm_version.major_version == 0 {
        anyhow::bail!("SHM extension not available (version 0)");
    }

    let bytes_per_pixel = 4usize;
    let size = (width as usize).checked_mul(height as usize).and_then(|v| v.checked_mul(bytes_per_pixel)).ok_or_else(|| anyhow!("capture size overflow"))?;
    if size == 0 { anyhow::bail!("zero-sized capture"); }

    // Allocate SysV shared memory segment
    let shmid = unsafe { libc::shmget(libc::IPC_PRIVATE, size, libc::IPC_CREAT | 0o600) };
    if shmid == -1 {
        anyhow::bail!("shmget failed: {}", std::io::Error::last_os_error());
    }
    // Ensure cleanup on exit
    struct ShmGuard(i32);
    impl Drop for ShmGuard {
        fn drop(&mut self) {
            unsafe { libc::shmctl(self.0, libc::IPC_RMID, std::ptr::null_mut()); }
        }
    }
    let _guard_rmid = ShmGuard(shmid);
    let shmaddr = unsafe { libc::shmat(shmid, std::ptr::null(), 0) };
    if shmaddr as isize == -1 {
        anyhow::bail!("shmat failed: {}", std::io::Error::last_os_error());
    }
    struct ShmatGuard(*mut libc::c_void);
    impl Drop for ShmatGuard {
        fn drop(&mut self) { unsafe { libc::shmdt(self.0); } }
    }
    let _guard_shmat = ShmatGuard(shmaddr);

    // Mark segment for removal immediately (server still holds reference via attach)
    // Keep shmid alive via guard; kernel will free when both detach.

    let seg = conn.generate_id()?;
    shm::attach(&conn, seg, shmid as u32, false)?.check().context("shm attach failed (maybe remote display or permission)")?;

    struct DetachGuard<'a, C: x11rb::connection::RequestConnection> { conn: &'a C, seg: x11rb::protocol::shm::Seg }
    impl<'a, C: x11rb::connection::RequestConnection> Drop for DetachGuard<'a, C> {
        fn drop(&mut self) { let _ = shm::detach(self.conn, self.seg); }
    }
    let _detach_guard = DetachGuard { conn: &conn, seg };

    // Issue SHM GetImage: server writes directly into our shared segment
    shm::get_image(&conn, root, left as i16, top as i16, width as u16, height as u16, u32::MAX, ImageFormat::Z_PIXMAP as u8, seg, 0)?.reply().context("shm get_image reply failed")?;
    // Data is now in shmaddr
    let slice = unsafe { std::slice::from_raw_parts(shmaddr as *const u8, size) };
    let mut bgra = Vec::with_capacity(size);
    // SHM data is in server's native format (typically BGRX/BGRA 32-bit). Copy and ensure alpha=255 where needed.
    // For 32-bit depth, each pixel is 4 bytes: B,G,R,pad/X. We expand pad to 255.
    // shm data may be BGRP? Just copy and force alpha.
    bgra.extend_from_slice(slice);
    // Ensure alpha channel is opaque if server wrote X (unused) byte
    for chunk in bgra.chunks_exact_mut(4) {
        if chunk[3] == 0 { chunk[3] = 255; }
    }
    Ok(bgra)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sub_480p_resolutions_and_preserves_aspect_ratio() {
        assert_eq!(ScreenResolution::from_str_loose("96p"), ScreenResolution::P96);
        assert_eq!(ScreenResolution::from_str_loose("144p"), ScreenResolution::P144);
        assert_eq!(ScreenResolution::from_str_loose("120"), ScreenResolution::P144);
        assert_eq!(ScreenResolution::from_str_loose("240p"), ScreenResolution::P240);
        assert_eq!(ScreenResolution::from_str_loose("360p"), ScreenResolution::P360);
        assert_eq!(ScreenResolution::from_str_loose("480p"), ScreenResolution::P480);
        assert_eq!(ScreenResolution::from_str_loose("720p"), ScreenResolution::P720);

        let (w, h) = fit_dimensions(3862, 2110, 256, 144);
        assert!(w <= 256 && h <= 144 && w >= 240);
    }
}

impl ScreenshotResult {
    pub fn blank_paper(&self) -> Option<[i32; 4]> {
        let bytes = base64::engine::general_purpose::STANDARD.decode(&self.base64_data).ok()?;
        let pixels = image::load_from_memory(&bytes).ok()?.to_rgb8();
        let (w, h) = pixels.dimensions();
        if w < 48 || h < 48 {
            return None;
        }
        let white = |x, y| pixels.get_pixel(x, y).0.iter().all(|v| *v >= 243);
        let (cx, cy) = (w / 2, h * 3 / 5);
        let mut l = cx;
        let mut r = cx;
        let mut t = cy;
        let mut b = cy;
        while l > 0 && white(l - 1, cy) {
            l -= 1;
        }
        while r + 1 < w && white(r + 1, cy) {
            r += 1;
        }
        while t > 0 && white(cx, t - 1) {
            t -= 1;
        }
        while b + 1 < h && white(cx, b + 1) {
            b += 1;
        }
        if r - l < w / 4 || b - t < h / 4 || t < h / 10 || l == 0 || r + 1 == w || b + 1 == h {
            return None;
        }
        let area = (b - t - 6) * (r - l - 6);
        let ink: usize = (t + 3..b - 3).map(|y| (l + 3..r - 3).filter(|&x| !white(x, y)).count()).sum();
        if ink > (area / 1000) as usize {
            return None;
        }
        let x = |v: u32| self.orig_left + v as i32 * self.orig_width / w as i32;
        let y = |v: u32| self.orig_top + v as i32 * self.orig_height / h as i32;
        Some([x(l + 3), y(t + 3), x(r - 3), y(b - 3)])
    }

    pub fn painted_canvas(&self) -> Option<[i32; 4]> {
        if let Some(blank) = self.blank_paper() {
            return Some(blank);
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(&self.base64_data).ok()?;
        let pixels = image::load_from_memory(&bytes).ok()?.to_rgb8();
        let (w, h) = pixels.dimensions();
        if w < 64 || h < 64 {
            return None;
        }
        let sample_bg = pixels.get_pixel(w / 12, h * 3 / 5).0;
        let is_bg = |x: u32, y: u32| -> bool {
            let p = pixels.get_pixel(x, y).0;
            let dr = (p[0] as i32 - sample_bg[0] as i32).abs();
            let dg = (p[1] as i32 - sample_bg[1] as i32).abs();
            let db = (p[2] as i32 - sample_bg[2] as i32).abs();
            dr <= 18 && dg <= 18 && db <= 18
        };
        let y_start = (h * 22) / 100;
        let y_end = (h * 94) / 100;
        let x_start = (w * 6) / 100;
        let x_end = (w * 95) / 100;

        let mut min_x = x_end;
        let mut max_x = x_start;
        let mut min_y = y_end;
        let mut max_y = y_start;
        for y in y_start..y_end {
            let mut row_non_bg = 0u32;
            for x in x_start..x_end {
                if !is_bg(x, y) {
                    row_non_bg += 1;
                }
            }
            if row_non_bg > (w / 5) {
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
        if max_y <= min_y + h / 5 {
            return None;
        }
        for x in x_start..x_end {
            let mut col_non_bg = 0u32;
            for y in min_y..=max_y {
                if !is_bg(x, y) {
                    col_non_bg += 1;
                }
            }
            if col_non_bg > (max_y - min_y) / 2 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
            }
        }
        if max_x <= min_x + w / 5 {
            return None;
        }
        let sx = |v: u32| self.orig_left + v as i32 * self.orig_width / w as i32;
        let sy = |v: u32| self.orig_top + v as i32 * self.orig_height / h as i32;
        Some([sx(min_x + 2), sy(min_y + 2), sx(max_x.saturating_sub(2)), sy(max_y.saturating_sub(2))])
    }
}
