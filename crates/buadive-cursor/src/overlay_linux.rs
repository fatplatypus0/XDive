// Linux X11 overlay — Phase 1 stub (real composited ARGB window in Phase 4).
// Keeps CursorAnimator API identical so agent/executor stays portable.
use x11rb::connection::Connection;
use anyhow::Result;
use buadive_core::SteeringHub;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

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
    _hub: SteeringHub,
}

impl CursorAnimator {
    pub fn start(hub: SteeringHub, _human_override: bool) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<CursorCmd>();
        // Stub worker: just drain commands, no X11 window yet.
        // Phase 4 will create 32-bit ARGB override_redirect window with xfixes input shape.
        std::thread::Builder::new().name("buadive-cursor-overlay".into()).spawn(move || {
            let mut state = CursorState { x: 0, y: 0, label: String::new(), visible: false };
            // Try to create X11 overlay window if DISPLAY available; otherwise stay headless.
            let x11_available = std::env::var("DISPLAY").is_ok();
            if x11_available {
                tracing::info!("Cursor overlay: X11 DISPLAY present, but Phase 1 renders headless (no window). Phase 4 will use x11rb 32-bit ARGB.");
            }
            for cmd in rx {
                match cmd {
                    CursorCmd::GlideTo { x, y, duration_ms, label, ripple: _ } => {
                        state.x = x; state.y = y; state.label = label; state.visible = true;
                        // Simulate glide duration without blocking agent
                        std::thread::sleep(Duration::from_millis(duration_ms.min(300)));
                    }
                    CursorCmd::Follow(x, y) => { state.x = x; state.y = y; }
                    CursorCmd::Hide => { state.visible = false; }
                    CursorCmd::Shutdown => break,
                }
                // In headless CI, we still update state but don't present.
                let _ = &state;
            }
        }).ok();
        Ok(Self { tx, _hub: hub })
    }

    pub fn glide_to(&self, x: i32, y: i32, duration_ms: u64, label: String, ripple: bool) -> bool {
        self.tx.send(CursorCmd::GlideTo { x, y, duration_ms, label, ripple }).is_ok()
    }
    pub fn follow(&self, x: i32, y: i32) { let _ = self.tx.send(CursorCmd::Follow(x, y)); }
    pub fn set_label(&self, label: String) { let _ = self.tx.send(CursorCmd::GlideTo { x: 0, y: 0, duration_ms: 0, label, ripple: false }); }
    pub fn hide(&self) { let _ = self.tx.send(CursorCmd::Hide); }
    pub fn shutdown(&self) { let _ = self.tx.send(CursorCmd::Shutdown); }
}

// Stub for X11 composited window helpers (Phase 4)
#[allow(dead_code)]
fn x11_present_argb(_x: i32, _y: i32, _pixmap: &[u8], _w: u32, _h: u32) -> Result<()> {
    // Phase 4: create 32-bit window, PutImage, map, use xfixes input shape
    Ok(())
}
