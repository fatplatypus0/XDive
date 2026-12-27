// Linux X11 Dynamic Notch — Phase 1 stub (full X11 ARGB + XGrabKey + tray in Phase 5).
// Keeps public API identical to Windows so `main.rs` stays portable.
use anyhow::{anyhow, Result};
use buadive_agent::{AgentHarness, harness::Activity};
use buadive_core::{AppConfig, NotchMode, SteeringHub};
use buadive_voice::VoiceEngine;
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const HOTKEY_TOGGLE_ID: i32 = 0xBD01;
const HOTKEY_LENS_ID: i32 = 0xBD03;

static NOTCH_ACTIVE: AtomicBool = AtomicBool::new(false);
static NOTCH_SHARED: OnceLock<Arc<NotchShared>> = OnceLock::new();

pub struct NotchShared {
    pub harness: AgentHarness,
    pub voice: VoiceEngine,
    pub hub: SteeringHub,
    pub config: Arc<RwLock<AppConfig>>,
    pub open_companion: Arc<AtomicBool>,
}

pub fn release_shortcut() {
    // On X11, XUngrabKey on root; Phase 1 stub just logs
    tracing::info!("release_shortcut (X11 stub)");
}

pub fn wake() {
    tracing::info!("notch wake (X11 stub)");
    NOTCH_ACTIVE.store(true, Ordering::Release);
}

pub fn spawn_dynamic_notch(shared: Arc<NotchShared>) -> Result<()> {
    let _ = NOTCH_SHARED.set(shared.clone());
    NOTCH_ACTIVE.store(true, Ordering::Release);
    let hub = shared.hub.clone();
    let config = shared.config.clone();

    // Headless stub thread: logs state, handles hub steering, but no X11 window yet.
    // Phase 5 will create 32-bit ARGB override_redirect dock window at top-center, position via _NET_WM_STRUT_PARTIAL.
    std::thread::Builder::new().name("buadive-notch-x11".into()).spawn(move || {
        tracing::info!("Dynamic Notch X11 stub started (no window until Phase 5). Hotkey Alt+Shift+Space will be XGrabKey on root.");
        // Simulate hotkey registration via XGrabKey if DISPLAY available
        if std::env::var("DISPLAY").is_ok() {
            // Try to grab Alt+Shift+Space (Mod1+Shift+space)
            match try_x11_grab_hotkey("Alt+Shift+Space") {
                Ok(_) => tracing::info!("X11 hotkey Alt+Shift+Space grabbed (stub)"),
                Err(e) => tracing::warn!("X11 hotkey grab failed (stub, Phase 5 will retry): {e}"),
            }
        } else {
            tracing::warn!("DISPLAY not set, notch running headless (no X11 hotkey)");
        }

        // Keep stub alive; watch hub for voice state changes to simulate notch mode changes
        loop {
            std::thread::sleep(Duration::from_millis(250));
            if hub.is_cancelled() { break; }
            // Check config notch mode?
            let _mode = config.read().notch_mode.clone();
            // Stub: just log every 30s
        }
    }).map_err(|e| anyhow!("failed to spawn notch stub thread: {e}"))?;

    // Tray: try ksni/libappindicator stub; fallback to notch click.
    if std::env::var("DISPLAY").is_ok() {
        let _ = try_x11_tray_stub();
    }

    Ok(())
}

fn try_x11_grab_hotkey(combo: &str) -> Result<()> {
    // Phase 5 real impl will use x11rb::protocol::xproto::grab_key with Mod1|Shift + KeyCode for space (65)
    // For stub, just try xdotool or check if x11rb connect succeeds
    let (conn, _) = x11rb::connect(None).map_err(|e| anyhow!("X11 connect failed: {e}"))?;
    tracing::info!("X11 grab hotkey stub: would grab {} on root via x11rb (conn={:?})", combo, conn);
    Ok(())
}

fn try_x11_tray_stub() -> Result<()> {
    // Phase 5 will use ksni (StatusNotifierItem) or tray-item crate.
    // Phase 1 stub: if tray available, log; otherwise notch click handles it.
    tracing::info!("X11 tray stub: StatusNotifierItem not yet implemented (Phase 5). Use notch click to open companion.");
    Ok(())
}

pub fn registered() -> bool { NOTCH_ACTIVE.load(Ordering::Acquire) }

pub fn rebind(previous: &str, requested: &str) -> Result<()> {
    tracing::info!("rebind hotkey {} -> {} (X11 stub, will XUngrab/XGrab)", previous, requested);
    // Phase 5: XUngrabKey for previous, XGrabKey for requested
    Ok(())
}

pub fn preview(path: &str) -> Result<()> {
    // Headless preview: render idle notch via tiny-skia without X11 window (same as Windows preview)
    // Reuse Windows preview rendering logic which is pure tiny-skia; for stub, just create a placeholder PNG
    let pixmap = tiny_skia::Pixmap::new(492, 114).ok_or_else(|| anyhow!("pixmap alloc failed"))?;
    // Minimal: encode as PNG
    let png_data = pixmap.encode_png().map_err(|e| anyhow!("png encode: {e}"))?;
    std::fs::write(path, png_data).map_err(|e| anyhow!("failed to write preview {}: {e}", path))?;
    tracing::info!("Notch preview written to {} (X11 stub placeholder)", path);
    Ok(())
}
