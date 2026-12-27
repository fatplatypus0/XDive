use anyhow::{anyhow, Context, Result};
use arboard::{Clipboard, ImageData};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub enum ClipboardContent {
    Text(String),
    Image { width: usize, height: usize },
    Empty,
}

pub fn clipboard_read(max_chars: usize) -> Result<ClipboardContent> {
    let mut cb = Clipboard::new().context("failed to open X11 clipboard")?;
    match cb.get_text() {
        Ok(text) => {
            let cap = max_chars.clamp(64, 32_000);
            let truncated: String = text.chars().take(cap).collect();
            if truncated.is_empty() {
                if let Ok(img) = cb.get_image() {
                    return Ok(ClipboardContent::Image { width: img.width, height: img.height });
                }
                return Ok(ClipboardContent::Empty);
            }
            Ok(ClipboardContent::Text(truncated))
        }
        Err(_) => {
            if let Ok(img) = cb.get_image() {
                return Ok(ClipboardContent::Image { width: img.width, height: img.height });
            }
            Ok(ClipboardContent::Empty)
        }
    }
}

pub fn clipboard_write_text(text: &str) -> Result<()> {
    let mut cb = Clipboard::new().context("failed to open X11 clipboard")?;
    cb.set_text(text.to_string()).context("failed to write text to X11 clipboard")
}

pub fn clipboard_write_image_rgba(width: usize, height: usize, rgba: Vec<u8>) -> Result<()> {
    let expected = width.checked_mul(height).and_then(|px| px.checked_mul(4)).ok_or_else(|| anyhow!("clipboard image dimensions overflow: {}x{}", width, height))?;
    if rgba.len() != expected {
        return Err(anyhow!("clipboard RGBA buffer size mismatch: got {}, expected {}", rgba.len(), expected));
    }
    let mut cb = Clipboard::new().context("failed to open X11 clipboard")?;
    cb.set_image(ImageData { width, height, bytes: Cow::Owned(rgba) }).context("failed to write image to X11 clipboard")
}

pub fn clipboard_write_image_file(raw_path: &str) -> Result<(PathBuf, u32, u32)> {
    let p = resolve_user_file_path(raw_path);
    if !p.exists() {
        return Err(anyhow!("image file not found: {}", p.display()));
    }
    let img = image::open(&p).with_context(|| format!("failed to decode image file {}", p.display()))?.to_rgba8();
    let (w, h) = img.dimensions();
    clipboard_write_image_rgba(w as usize, h as usize, img.into_raw())?;
    Ok((p, w, h))
}

pub fn clipboard_write_files(paths: &[String]) -> Result<Vec<PathBuf>> {
    let mut resolved = Vec::new();
    for raw in paths {
        let p = resolve_user_file_path(raw);
        if !p.exists() {
            return Err(anyhow!("file not found for clipboard copy: {}", p.display()));
        }
        let abs = std::fs::canonicalize(&p).unwrap_or(p);
        resolved.push(abs);
    }
    if resolved.is_empty() {
        return Err(anyhow!("clipboard_copy_files requires at least one file path"));
    }
    // Try xclip text/uri-list (standard for Nautilus, Dolphin, etc.)
    let uris: String = resolved.iter().map(|p| format!("file://{}", p.display())).collect::<Vec<_>>().join("\n") + "\n";
    // Try xclip, then xsel, then wl-copy fallback
    let mut tried = Vec::new();
    for (prog, args) in [
        ("xclip", vec!["-selection", "clipboard", "-t", "text/uri-list"]),
        ("xclip", vec!["-selection", "clipboard", "-t", "text/uri-list", "-i"]),
        ("xsel", vec!["--clipboard", "--input"]),
    ] {
        let mut cmd = Command::new(prog);
        cmd.args(&args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        match cmd.spawn() {
            Ok(mut child) => {
                if let Some(mut stdin) = child.stdin.take() {
                    use std::io::Write;
                    let _ = stdin.write_all(uris.as_bytes());
                }
                if let Ok(st) = child.wait() { if st.success() { return Ok(resolved); } tried.push(format!("{} failed: {}", prog, st)); }
            }
            Err(e) => tried.push(format!("{} not found: {}", prog, e)),
        }
    }
    // Also try arboard text fallback (some apps accept newline-separated paths)
    if let Ok(mut cb) = Clipboard::new() {
        if cb.set_text(uris.clone()).is_ok() { return Ok(resolved); }
    }
    Err(anyhow!("Failed to copy files to clipboard (tried xclip/xsel). Install xclip: sudo apt install xclip. Tried: {}", tried.join(", ")))
}

fn resolve_user_file_path(raw: &str) -> PathBuf {
    let t = raw.trim().trim_matches('"').trim_matches('\'');
    let p = Path::new(t);
    if p.is_absolute() {
        return p.to_path_buf();
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/home/user"));
    let low = t.to_ascii_lowercase();
    for (prefix, folder) in [("downloads/", "Downloads"), ("downloads\\", "Downloads"), ("desktop/", "Desktop"), ("desktop\\", "Desktop"), ("documents/", "Documents"), ("documents\\", "Documents")] {
        if low.starts_with(prefix) {
            return home.join(folder).join(&t[prefix.len()..]);
        }
    }
    if let Some(rest) = t.strip_prefix("~/") { return home.join(rest); }
    PathBuf::from(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipboard_resolves_home_shorthand() {
        let p = resolve_user_file_path("~/Documents/test.txt");
        assert!(p.to_string_lossy().contains("Documents"));
    }
}
