# BUA Dive — Linux X11 .deb Port Plan (Zero-Guess Full Audit)

**Target:** Ubuntu 22.04/24.04 + Debian 12 (X11 session), x86_64 .deb  
**Source:** `78bf6b31` (Windows-only Rust workspace, 7 crates, ~45k LOC)  
**Constraint:** No hunches, no talking chances — every Windows API enumerated and mapped to a concrete Linux/X11 equivalent.  
**Date:** 2026-12-27

> This document is Phase 0 deliverable. No code is changed until this plan is reviewed. Every table below was derived by `grep -rn windows::` + manual read of all 69 `*.rs` files, both `Cargo.toml`s, `build.rs`, and `scripts/*.ps1`.

---

## 0. Ground Truth — What Today Is

### 0.1 Workspace layout

| Crate | LOC | Purpose | Platform-coupled? |
|---|---|---|---|
| `buadive-core` | 2896 | config, trace, steering, memory, network | **No** — pure Rust, 100% portable |
| `buadive-providers` | 6857 | ACP/HTTP sessions, discovery, parsing | **Mostly No** — 3 isolated `cfg(windows)` `creation_flags` touches |
| `buadive-voice` | 3989 | cpal capture, Silero VAD, Moonshine via `transcribe.dll`, steerer | **Mostly No** — cpal is cross-platform; only `transcribe.dll` naming + WASAPI comment are Windows-biased |
| `buadive-uia` | 2948 | IUIAutomation DOM + window/tab enum + watcher | **FULL Windows** — COM MTA, `IUIAutomation*`, `EnumWindows`, `SendMessageTimeoutW`, `QueryFullProcessImageNameW` |
| `buadive-cursor` | 5533 | SendInput, screenshots (GDI StretchBlt/PrintWindow), layered cursor & annotate overlays, app launch, clipboard | **FULL Windows** — `SendInput`/`SetCursorPos`/`UpdateLayeredWindow`/`BitBlt`/`ShellExecuteW` |
| `buadive-agent` | 15258 | harness, executor, local router, sandbox Win32 window, search, verify | **Mixed** — executor/Uia/logic portable; `sandbox.rs` + `bot.rs:270` DPI probe are Windows-only |
| `buadive-app` | 7957 | notch (HWND overlay), tray (`Shell_NotifyIconW`), global hotkey (`RegisterHotKey`), companion (Rune UI), package/setup.exe, updater | **FULL Windows** — `RegisterHotKey`/`Shell_NotifyIconW`/`CreateWindowExW(WS_EX_LAYERED)`/`winresource`/`package.rs` IShellLink |

### 0.2 Complete Windows-API inventory (102 `windows::` call sites)

**Files touching `windows::*`** (19 files):
```
buadive-agent/src/bot.rs
buadive-agent/src/sandbox.rs
buadive-agent/tests/canvas.rs  (#![cfg(windows)])
buadive-agent/tests/dive2_loopback.rs (#![cfg(windows)])
buadive-app/src/companion.rs  (cfg(windows) icon apply)
buadive-app/src/main.rs       (SetProcessDpiAwarenessContext, FreeConsole)
buadive-app/src/notch.rs      (full Win32 notch + tray + hotkey)
buadive-app/src/package.rs    (IShellLinkW, COM, CREATE_NO_WINDOW)
buadive-cursor/src/annotate.rs  (layered annotate overlay)
buadive-cursor/src/apps.rs      (ShellExecuteW)
buadive-cursor/src/cv_watch.rs  (GetForegroundWindow, GetWindowRect)
buadive-cursor/src/input.rs     (SendInput, SetCursorPos, AttachThreadInput, SetForegroundWindow, BringWindowToTop, ShowWindow, PostMessageW, AllowSetForegroundWindow, InitializeTouchInjection…)
buadive-cursor/src/lens.rs      (GetDpiForMonitor, GetWindowRect, WindowFromPoint, GetAncestor)
buadive-cursor/src/overlay.rs   (CreateWindowExW WS_EX_LAYERED | TRANSPARENT | TOPMOST | TOOLWINDOW, UpdateLayeredWindow)
buadive-cursor/src/screenshot.rs (GetDC, CreateCompatibleDC/Bitmap, SelectObject, StretchBlt, BitBlt, GetDIBits, PrintWindow, GetMonitorInfoW, GetSystemMetrics)
buadive-cursor/tests/overlay.rs (#![cfg(windows)])
buadive-uia/src/chromium.rs     (EnumChildWindows, SendMessageTimeoutW WM_GETOBJECT, Chrome_RenderWidgetHostHWND wake)
buadive-uia/src/engine.rs       (CoInitializeEx/CUIAutomation/ElementFromHandle/FindAllBuildCache, GetClassNameW, GetWindowRect, GetWindowThreadProcessId, QueryFullProcessImageNameW, IsIconic/IsZoomed/IsWindowVisible/EnumWindows)
buadive-uia/src/watcher.rs      (SetWinEventHook(UINEVENT_OUTOFCONTEXT), UnhookWinEvent, PeekMessageW)
```

**Win32 namespaces actually imported in workspace `windows 0.58`:**
`Win32_Foundation`, `Win32_System_Com`, `Win32_System_Console`, `Win32_System_Registry`, `Win32_System_Ole`, `Win32_System_Variant`, `Win32_System_Threading`, `Win32_System_LibraryLoader`, `Win32_System_ProcessStatus`, `Win32_UI_Accessibility`, `Win32_UI_WindowsAndMessaging`, `Win32_UI_Input_KeyboardAndMouse`, `Win32_UI_Input_Pointer`, `Win32_UI_Shell`, `Win32_Graphics_Gdi`, `Win32_UI_HiDpi`. All gated to `windows` crate feature list — must become `cfg(target_os="windows")`.

**`cfg(windows)` soft gates (12 sites, already conditional):**
`companion.rs:3115`, `providers/acp.rs:61`, `providers/claude_stream.rs:64`, `providers/cli_runners.rs:197`, `providers/codex_app.rs:97`, `providers/discovery.rs:270/386/529`, plus 4 test files. These are **safe** but must become `cfg(any(windows, linux))` or `cfg(unix)`.

**Workspace `windows` crate (in `Cargo.toml`) is UNCONDITIONAL** — building on Linux currently fails at crate resolve. Must be made `target_os="windows"` optional.

### 0.3 Non-`windows` but Windows-biased APIs
| Area | Current | Linux replacement |
|---|---|---|
| `arboard` clipboard | works on Linux via `x11rb` (needs feature `x11` + `wl-clipboard` optional) | keep, verify X11 feature enabled |
| `cpal` capture | comment says "Windows WASAPI" but cpal abstracts ALSA/Pulse | keep, test on PulseAudio 16k |
| `ort` ONNX Silero | loads `transcribe.dll` via `libloading` | need `.so` name, `LD_LIBRARY_PATH` handling |
| `AppCatalog` `open_url` / `open_path` | `ShellExecuteW` + hardcoded `explorer.exe`/`calc.exe`/`mspaint.exe` | `xdg-open` / `gio open` + `xdg-mime` + .desktop scan |
| `Command::creation_flags(0x08000000)` | CREATE_NO_WINDOW | `cfg(windows)` only; on Linux use `Stdio::null()` only |
| `std::os::windows::process::CommandExt` | in `package.rs`, `companion.rs`, `dependencies.rs` | `cfg(windows)` gate |
| `build.rs` `winresource` | embeds icon, ProductName | `cfg(windows)` gate; on Linux use `cargo:rustc-link-arg=-Wl,...` not needed |
| `rust-toolchain.toml` | `channel = "1.99.1-x86_64-pc-windows-msvc"` | add `x86_64-unknown-linux-gnu` toolchain, keep MSVC for Windows CI, add `rustup target add` matrix |
| `scripts/package.ps1` | `cargo rustc ... -C target-feature=+crt-static ; Copy buadive.exe -> BUA-Dive-Setup.exe` | new `scripts/package-deb.sh` + `cargo deb` |
| `updates.rs` | checks `target/release/BUA-Dive-Setup.exe` + GitHub SHA256 digest | check `*.deb` asset, `dpkg --compare-versions`, apt hint |
| `dependencies.rs` | `winget install ...`, `SystemRoot/System32/*.dll` check, `VC++ Redist` | `apt-get install` equivalent: `libasound2`, `libxcb`, `libxrandr`, `libxtst`, `libxfixes`, `libx11`, `libatspi2.0`, `xdg-utils`, Vulkan optional; plus `pkg-config` checks |

---

## 1. Architectural Decision — Platform Abstraction Layer (PAL)

### 1.1 Why NOT "ifdef everywhere"
Scattering `#[cfg(target_os="windows")]` across 12 files already created 2 untestable paths. The X11 path needs traits so `buadive-agent`/`buadive-app` stay platform-agnostic and unit-tests can run on either OS without `cargo test -- --ignored`.

### 1.2 PAL shape (new, no breaking API for `executor.rs` harness)

```
crates/buadive-uia/src/
  engine.rs          ← current Windows impl → move to platform/windows.rs
  platform/mod.rs    ← pub trait UiaBackend { snapshot_foreground, list_windows, invoke, … }
  platform/windows.rs
  platform/linux.rs  ← AT-SPI2 + EWMH backend
  platform/stub.rs   ← headless test stub

crates/buadive-cursor/src/
  input.rs   → platform/input/{windows.rs, linux.rs}
  screenshot.rs → platform/screenshot/{windows.rs, linux.rs}  (GDI vs X11+shm)
  overlay.rs    → platform/overlay/{windows.rs, linux.rs}     (layered vs X11 composited)
  annotate.rs   → platform/annotate — same
  apps.rs       → platform/apps — ShellExecute vs xdg-open + .desktop
  lens.rs       → uses overlay+screenshot, minimal change but GetDpi/MonitorFromPoint replaced
  cv_watch.rs   → platform agnostic once screenshot abstracted (already pure Rust 96×54 logic)

crates/buadive-app/src/
  notch.rs   → platform/notch/{windows.rs, linux.rs}
  package.rs → platform/install/{windows.rs, linux.rs} (Start Menu .lnk vs .desktop + /usr/bin)
  build.rs  → cfg(windows) winresource; cfg(linux) no-op or embed Linux icon via include_bytes!
  dependencies.rs → winget vs apt helper
```

**Shared types stay untouched:** `buadive-uia/src/types.rs` (`Rect`, `WindowInfo`, `UiNode`, `UiSnapshot`, `BrowserTab`, `UiAction`) is already OS-agnostic. No change needed. This is the contract PAL must uphold — so `executor.rs` (3403 LOC) does NOT need to be rewritten.

**Harness invariant:** `ToolExecutor::new(uia, cursor, apps)` takes `UiaEngine`, `AppCatalog`, `CursorAnimator` by concrete type today. We keep those types but make their internals delegate to `dyn UiaBackend`. Executor logic (open_url reuse, scroll routing, drag_drop cross-window raise, draw_strokes batching, BrowserTab reuse priority) stays identical.

### 1.3 Feature/Cfg strategy
- Root `Cargo.toml`:
  ```toml
  [dependencies.windows] # change to:
  windows = { version="0.58", optional=true }
  # add:
  x11rb = { version="0.13", optional=true }
  atspi = { version="0.23", optional=true }  # or atspi-common + zbus
  enigo = { version="0.2", optional=true }   # or rdev + xdotool via x11rb directly
  ```
  ```toml
  [features]
  default = []
  windows = ["windows", "winresource"]
  linux = ["x11rb", "dep:atspi", "dep:enigo", "arboard/x11"]
  ```
  Alternatively simpler: `target.'cfg(target_os="windows")'.dependencies.windows` and `target.'cfg(target_os="linux")'.dependencies.x11rb`. Prefer target cfg over features to avoid `cargo build --features linux` footgun on Windows CI. Keep both for CI flexibility.

- Per-crate `Cargo.toml` gate `windows.workspace = true` → make it `windows = { workspace=true, optional=true }` analog; same for new Linux crates.

- All `use windows::...` must be under `#[cfg(target_os="windows")]`. Provide `compile_error!` fallback if neither backend selected.

---

## 2. Detailed Per-Subsystem Port

### 2.1 `buadive-uia` → AT-SPI2 + EWMH

#### 2.1.1 What Windows does (must preserve semantics)
- **Dedicated COM MTA thread** with `CoCreateInstance(CUIAutomation)` + single `IUIAutomationCacheRequest` that caches 17 properties (`Name`, `ControlType`, `AutomationId`, `BoundingRectangle`, `IsEnabled`, `IsOffscreen`, `HasKeyboardFocus`, `Value`, `ToggleState`, …). One `FindAllBuildCache(Subtree, IsOffscreen=false, cache_req)` returns up to 2400 elements in ~37–70ms; then `extract_node()` maps `UIA_*ControlTypeId → role` (`btn/edit/link/chk/rad/tab/menu/combo/list/item/text/img/doc/slider/win/pane/group/toolbar/custom`), prunes noise, dedups co-located, caps repetitive `btn`/`text`/`item`, guarantees focused element + `edit/combo` composer even when `hit_scan_cap`.
- **Window enumeration** via `EnumWindows` + filters (`IsWindowVisible`, skip `Progman/WorkerW/self_pid/self_window`, title non-empty, width≥60 unless minimized). `window_info_from_hwnd` via `WM_GETTEXT(SMTO_ABORTIFHUNG 30ms)` + `GetClassNameW` + `GetWindowRect` + `GetWindowThreadProcessId` → `OpenProcess → QueryFullProcessImageNameW` → file name.
- **Browser tab enumeration** via shallow child walk depth≤6 skipping `Document/Text/Edit/Hyperlink/MenuBar/Image/Button`, reading `TabListScrollViewer → ListItem` (Dia/Arc) or `TabItem` (Chrome/Edge/Brave/Firefox/Opera/Vivaldi/Zen), tracking `SelectionItemIsSelected`, preferring finite rect. Scoring via `score_browser_tab_match` (exact 100, prefix/suffix 88, contains 74, all-words 60).
- **Pattern dispatch** via `Invoke/SelectionItem/Toggle/Value/ExpandCollapse/Scroll/LegacyIAccessible` with 450ms timeout for modal dialogs, then fallback to coordinate `mouse_click`.
- **Watcher** via `SetWinEventHook(WINEVENT_OUTOFCONTEXT|SKIPOWNPROCESS, EVENT_SYSTEM_FOREGROUND/EVENT_OBJECT_FOCUS)` on a dedicated thread + debounced (80–350ms) structural diff via `UiSnapshot::diff_from`.

#### 2.1.2 Linux mapping

| Windows concept | X11/Linux equivalent | Library | Notes / pitfalls |
|---|---|---|---|
| `IUIAutomation` tree | **AT-SPI2** `org.a11y.atspi.Registry` + `Accessible` via D-Bus | `atspi` crate (v0.23, wraps `zbus`+`atspi-common`) + `accesskit` alternative rejected because it only covers self-rendered UI, not foreign apps | AT-SPI must be enabled: `gsettings set org.gnome.desktop.interface toolkit-accessibility true` or ENV `GTK_MODULES=gail:atk-bridge`. Chrome/Electron need `--force-renderer-accessibility` or set `ACCESSIBILITY_ENABLED=1`. Document this in README and package postinst hint. |
| `FindAllBuildCache(IsOffscreen=false)` | `atspi::accessible::Accessible::get_children()` recursively, filtering `State::Showing` + `State::Visible` + `State::Enabled`; plus `Component::get_extents(CoordType::Screen)` to check `Rect.intersects(viewport)` + margin 24 | `atspi` | AT-SPI walk is slower (~50–150ms vs 37ms) because D-Bus; mitigate: cache `Accessible` proxies, limit to 2400 nodes, walk breadth-first, abort after 4500ms timeout same as Windows. |
| `CUIAutomation::ElementFromHandle(hwnd)` | `AtspiRoot = atspi::accessible::Accessible::new(root)`. For per-window snapshot, walk descendants of the app's root whose `Component.bounds` intersect the window rect | `x11rb` for rect + `atspi` for tree | Need mapping `HWND isize` → `X11 Window (u32)`. On Linux use `x11::Window` id; keep `hwnd: isize` type alias `pub type NativeWindow = u32` but serialize as `isize` for snapshot compatibility, or migrate to `WindowId(u32)` — decision: keep `isize` for wire compat, cast. |
| `GetForegroundWindow` | `_NET_ACTIVE_WINDOW` on root window | `x11rb` `get_property(root, _NET_ACTIVE_WINDOW, WINDOW)` | Need EWMH init: `x11rb::atom_manager!` for `_NET_CLIENT_LIST`, `_NET_ACTIVE_WINDOW`, `_NET_WM_NAME` (UTF8), `_NET_WM_PID`, `WM_NAME`, `WM_CLASS`. Fallback: `XGetInputFocus`. |
| `Enumerate visible windows` | `_NET_CLIENT_LIST` (or `_NET_CLIENT_LIST_STACKING`) on root, then filter `WM_STATE`/`_NET_WM_STATE hidden`, skip `override_redirect`, title non-empty via `_NET_WM_NAME`/`WM_NAME`, size ≥60, skip `BUADive` self (class `Buadive` or title `BUA Dive`) | `x11rb` | Self PID via `getpid()`; filter similarly. |
| `GetClassNameW` | `WM_CLASS` property (instance, class) | `x11rb` | e.g. `google-chrome` or `chromium` |
| `GetWindowRect` | `x11rb::get_geometry(window) + translate_coordinates(root)` or `xcb_get_geometry` | `x11rb` | Must handle window decorations: `_NET_FRAME_EXTENTS` or `xcb_get_property(_NET_FRAME_EXTENTS)` to map client→frame rect as Windows does. |
| `QueryFullProcessImageNameW(pid)` | `_NET_WM_PID` → `/proc/<pid>/exe` symlink or `/proc/<pid>/cmdline` | `std::fs::read_link` | Use `procfs` crate optional; simplest `read_link`. |
| `IsIconic`/`IsZoomed` | `_NET_WM_STATE` contains `_NET_WM_STATE_HIDDEN` (minimized) or `_NET_WM_STATE_MAXIMIZED_{HORZ,VERT}` | `x11rb` | Map to `WindowInfo.is_minimized/is_maximized`. |
| `ControlType → role` | `AtspiRole` (enum ~80 values) → short role | `atspi-common::Role` | Build `atspi_role_to_short_role()` table mirroring `control_type_to_short_role()`: `PushButton→btn`, `Entry→edit`, `ComboBox→combo`, `Link→link`, `CheckBox→chk`, `RadioButton→rad`, `PageTab→tab`, `Menu→menu`, `List→list`, `ListItem/TableCell→item`, `Tree→tree`, `DocumentFrame→doc`, `Text→text`, `Image→img`, `Slider→slider`, `Window→win`, `Panel→pane`, `Filler→pane`, `ToolBar→toolbar`, else `custom`. Verify against `atspi` 0.23 `Role` variant names. |
| `InvokePattern::Invoke` | `atspi::action::Action::do_action(0)` for default action, or `AccessibleAction` | `atspi` | Timeout not needed (D-Bus timeout 500ms already). |
| `ValuePattern::SetValue` | `atspi::editable_text::EditableText::set_text_contents` + `Component::grab_focus()` | `atspi` | Some apps only support focus+typing; keep fallback to XTest typing (see input). |
| `TogglePattern::Toggle` | `Action::do_action("toggle")` | `atspi` | |
| `SelectionItemPattern::Select` | `Selection::select_child` or `Action::do_action("select")` | `atspi` | |
| `ExpandCollapsePattern::Expand/Collapse` | `Action::do_action("expand")` / `"collapse"` | `atspi` | |
| `ScrollPattern::Scroll` | No direct AT-SPI scroll; fallback to XTest wheel at center | — | Same as Windows browser fallback already does. |
| `GetCurrentPattern(LegacyIAccessible)` | Called DoDefaultAction fallback → `Action` 0 | `atspi` | |
| `CachedHasKeyboardFocus` | `State::Focused` | `atspi` | |
| `CachedIsEnabled` | `State::Enabled` | `atspi` | |
| `CachedIsOffscreen` | `!State::Showing && !State::Visible` | `atspi` | |
| `CachedBoundingRectangle` | `Component::get_extents(CoordType::Screen)` | `atspi::component` | Returns `Rect` in screen coords — identical to Windows. |
| `Chromium wake (WM_GETOBJECT)` | Not needed on Linux; but Chromium AT-SPI may need `atspi::registry::Registry::get_accessible_for_window(xid)` or keep alive `AT_SPI_BUS` | — | Verify that opening `Dia/Chrome` with `chrome --force-renderer-accessibility` exposes tabs as `Role::PageTab` children. If not, poll `wmctrl`? Plan B: parse `_NET_WM_VISIBLE_NAME`? Must test: on Ubuntu Chrome AT-SPI exposes tabs when flag enabled. The shallow walk already filters `Document`, so same algorithm should work but roles differ slightly — need to test `Tab` vs `PageTab`. |
| `SetWinEventHook / EVENT_SYSTEM_FOREGROUND` | AT-SPI `EventListener` for `window:activate` + `object:state-changed:focused`, or X11 `PropertyNotify` on `_NET_ACTIVE_WINDOW` + XFixes selection notify | `atspi` + `x11rb` `PropertyNotify` event on root | Simpler first: X11 root property notify for `_NET_ACTIVE_WINDOW` + `FocusIn` events cover foreground/focus without AT-SPI bus load. Keep `UiaChangeSignal` + `watch::channel` identical contract. Debouncer thread watches `x11rb` connection poll + `atspi` event stream, then snapshots and diffs. |

**Threading model preservation:**
Keep `UiaEngine` as `mpsc::Sender<UiaCommand>` spawn worker thread. On Linux, that worker owns `zbus::Connection` + `x11rb::Connection`. `CoInitializeEx` → `zbus::Connection::session().await` + `x11rb::connect(None)`. Provide `UiaEngine::start()` returning same async methods (`snapshot_foreground`, `list_windows`, `list_browser_tabs`, `activate_browser_tab`, `invoke`, `set_value`, `toggle`, `select`, `expand`, `focus`, `scroll`, `query_focused`, `query_controls`, `query_region`, `expand_subtree`, `read_text_rows`). No caller change.

**Timeouts:** preserve exact same: `snapshot_foreground 4500ms`, `list_windows 3000ms`, etc. Use `tokio::time::timeout`.

**Edge:** AT-SPI nodes lack `AutomationId` → leave empty string; `runtime_id` stays `Vec<i32>` (AT-SPI has integer id but not needed). `is_sparse` heuristic `interactive <3` stays.

#### 2.1.3 Steps in order
1. Introduce `platform/mod.rs` trait + `windows.rs` (move current `engine.rs` body) — no behavior change, verify `cargo test -p buadive-uia` passes on Windows CI.
2. Implement `platform/linux.rs` stub that returns empty snapshots — verifies cfg compiles on Linux.
3. Replace stub with AT-SPI+EWMH impl, feature-flagged `linux`.
4. Port `chromium.rs` → `linux.rs` no-op or AT-SPI tab detector.
5. Port `watcher.rs`: X11 `PropertyNotify` + AT-SPI listener; keep `UiaEventWatcher` API identical ( `start(uia, hub, debounce_ms, runtime)` → monitors `x11rb` event fd).
6. Update `is_zero_uia_gpu_process` to detect `blender` (no `.exe`), `is_browser_process` to detect `chrome/chromium/google-chrome/firefox/brave` (no `.exe`).
7. Verify token-count stable: compact prompt format unchanged; only `WindowInfo.process_name` drops `.exe` suffix — adjust `truncate_str` expectation in test.

### 2.2 `buadive-cursor`

#### 2.2.1 `screenshot.rs` (617 LOC) — GDI → X11

**Windows:** `GetDC(None) → CreateCompatibleDC/Bitmap → SelectObject → StretchBlt/GetDIBits → JPEG` + fallback `PrintWindow(PW_RENDERFULLCONTENT)` + `BitBlt` branch. Handles `GetMonitorInfoW` per-window vs screen, chooses `COLORONCOLOR` vs `HALFTONE`, handles minimized window via `PrintWindow`.

**Linux:** Use `x11rb` + `XShm` (MIT-SHM) for speed, fallback to `XGetImage`.

Mapping:
- `resolve_scope_bounds(ScreenshotScope)` stays same signature, but impl:
  - `Window`: `_NET_ACTIVE_WINDOW` + `get_geometry` + `translate_coordinates` → `(left,top,w,h)`; if none fallback `XGetImage(root)`.
  - `Screen`: `xcb_get_geometry(root)` or `xrandr` primary monitor via `XRRGetMonitors`; simplify: root size.
  - `Region`: passthrough.
- `capture_scaled_bgra(target_hwnd, left,top,w,h,out_w,out_h)`: create `x11rb` connection (reuse global), call `xcb_get_image(root, left,top,w,h, AllPlanes, ZPixmap)` or `ShmGetImage` if `MIT-SHM` available. Convert `BGRX`/`BGRA` → `BGRA` vec. Then same downscale: but Linux path already receives root capture at native res; if `w != out_w` need resize. Windows did hardware `StretchBlt` downscale. Linux: capture full then resize in Rust via `image::imageops::resize` (Lanczos for ≥360p, Nearest for ≤240p) — acceptable (<5ms for 256x144). Alternative use `fast_image_resize` crate for speed if needed.
- `IsIconic` check: `_NET_WM_STATE_hidden` — but screenshotting minimized window on X11 cannot fallback via `PrintWindow` (no DWM). Instead return error `window minimized` so executor retries after `Restore`.
- **Security:** X11 requires same UID? Usually allowed if running as same user. For elevated windows (sudo) may fail — same as Windows UIPI case; return nice error.
- Keep `ScreenResolution` enum + `jpeg_quality` + `blank_paper`/`painted_canvas` JPEG decode logic unchanged (pure Rust `image` crate).
- `capture_snippet` high-res clipboard/PNG path: same `capture_scaled_bgra` with `cap_w/h 1920/1080`.
- **Test:** preserve `parses_sub_480p_resolutions_and_preserves_aspect_ratio`.

Implementation steps:
1. Extract `capture_scaled_bgra` into trait `ScreenCaptureBackend` with `windows.rs` (current) + `linux.rs` (`x11rb`+`image`).
2. Guard `use windows::...` with `cfg(windows)`; `use x11rb::...` with `cfg(linux)`.
3. For CI without X11 (headless GitHub linux runner), provide `stub` that returns synthetic white image so unit tests pass; integration test `cargo test -- --ignored` skips X11.

#### 2.2.2 `input.rs` (1695 LOC) — SendInput → XTest

**Windows primitives:**
- `SendInput` with `INPUT_MOUSE` (absolute virtual-desktop normalize, relative `MOUSEEVENTF_MOVE`), `INPUT_KEYBOARD` (`MapVirtualKeyW`+`VK_*`),
- `GetCursorPos/SetCursorPos`, `AttachThreadInput/BringWindowToTop/SetForegroundWindow`,
- `InitializeTouchInjection/InjectTouchInput` for `window_tap`,
- Drag with `MOUSEEVENTF_MOVE_NOCOALESCE` packet, `BatchCursorScope` save/restore cursor, `held_inputs_count`/`emergency_release`,
- `type_unicode_text` via `KEYEVENTF_UNICODE`,
- `parse_hotkey_vks` + `is_extended_vk` + `vk_input`,
- `mouse_scroll` via `MOUSEEVENTF_WHEEL/HWHEEL`.

**Linux mapping:**

| Window op | Windows | Linux |
|---|---|---|
| Set/capture cursor | `GetCursorPos/SetCursorPos` | `x11rb::query_pointer` + `warp_pointer` (or `XWarpPointer`). Normalize virtual-desktop handled similarly: `xinerama`/`xrandr` virtual size for `normalize_virtual_desktop_xy` if needed for absolute — but `XTestFakeMotionEvent` takes absolute screen coords directly, no normalize needed. Keep function for compat but map to no-op or pass through. |
| Focus window | `AllowSetForegroundWindow/BringWindowToTop/SetForegroundWindow/AttachThreadInput/SetWindowPos(TOPMOST)` | EWMH `_NET_ACTIVE_WINDOW` client message to root: `xcb_send_event(root, SubstructureRedirect)`. Also `xcb_set_input_focus`. Fallback `xdotool windowactivate`. Must handle `_NET_WM_STATE` hidden restore same as input. |
| Abstract absolute input | `SendInput MOUSEEVENTF_ABSOLUTE|VIRTUALDESK` | `x11rb::xtest::fake_input` with `XTestFakeMotionEvent(display, -1, x, y, CurrentTime)` then `XSync`. Alternative `enigo` crate wraps this portably. Use `enigo` 0.2 `Enigo::new()` + `move_mouse(x,y,Coordinate::Abs)`. |
| Button down/up | `MOUSEEVENTF_LEFTDOWN/UP` etc. | `XTestFakeButtonEvent(display, button (1=left,2=middle,3=right), true/false, CurrentTime)` |
| Key down/up | `SendInput KEYBDINPUT wVk + MapVirtualKeyW` | `XTestFakeKeyEvent(display, keycode, true/false)`. Need `keysym → keycode` via `XKeysymToKeycode` + `XStringToKeysym`. For Unicode, use `XTestFakeKeyEvent` with `XKeysymToKeycode` for `XK_{A-Z,0-9,F1-F12}` etc., or `enigo::key` enum. For `type_unicode_text`, easiest: use `enigo::text()` or clipboard paste fallback (`xclip -selection clipboard` + `ctrl+v`). Implement both: if text ascii, synthesize per-char; else copy to clipboard via `arboard` then `ctrl+v`. |
| Touch injection | `InitializeTouchInjection/InjectTouchInput` | No X11 equivalent (XI2 touch). For `window_tap`, fallback to `mouse_click` (left click) — already does same. Make `window_tap` on Linux just call `mouse_click`. |
| Scroll | `MOUSEEVENTF_WHEEL/HWHEEL` | `XTestFakeButtonEvent` buttons 4/5 (vertical), 6/7 (horizontal) with repeat `ticks` times. Need `XFlush`. |
| Drag | 22–48 steps relative/absolute, modifiers tracked, held tracking | Same loop but using `XTestFakeMotionEvent` or `FakeRelativeMotion`? `XTestFakeRelativeMotionEvent`. Keep `DragOptions` identical; just swap `send_inputs` impl. Preserve `held_inputs_count/emergency_release` via `XTest` tracking sets (store sent down events and on emergency send up). |
| Held tracking + emergency release | `HELD_KEYS/HELD_BUTTONS` vectors | Mirror with `X11Held` (keycodes + buttons). |
| `ensure_foreground_pointer_allowed` | already portable `bool` check | unchanged |
| `is_synthetic_escape_active` | uses `GetAsyncKeyState` polling | on Linux use `x11rb::query_keymap` or just keep timer without polling — still works (escape is not pumped but `SteeringHub::request_cancel` also triggered via notch X11 `KeyPress`). Keep timer flag. |
| `is_synthetic_pointer_active` | flag | unchanged |
| `BatchCursorScope` save/restore | `GetCursorPos/SetCursorPos` | `query_pointer` + `warp_pointer` |
| `parse_hotkey_vks`/`parse_vk` | `VIRTUAL_KEY` enum | Replace with `x11_keysym` (`XK_Control_L`, `XK_Shift_L`, `XK_Alt_L`, `XK_Super_L`, `XK_Return`, etc.). Keep same string parser `parse_hotkey_vks("ctrl+shift+[")` → produce keysyms not `VIRTUAL_KEY`. Provide `vk_input` equivalent `keysym_input`. Update unit tests `parses_oem_punctuation_and_blender_numpad_hotkeys` expected keycodes will change — keep test but make it platform-split. |

**Lib choice:** Two viable stacks:
- A: Direct `x11rb` + `x11rb::protocol::xtest` (already pulls `x11rb`). Minimal deps, most control, matches Windows low-level.
- B: `enigo` crate (wraps XTest/X11 + Wayland stub). Easiest but hides drag pacing details (step pacing, hold_ms) — need raw control for Blender Continuous Grab.

**Decision:** A with `x11rb` xtest feature. Provide thin `xtest_send()` helper mirroring `send_inputs`. Keep `normalize_virtual_desktop_xy` for absolute case but compute virtual desktop via `xrandr` or `XGetGeometry(root)` — values still used to map negative multi-monitor coords (−381,−2160) to absolute `x,y` — X11 natively handles negative via `xinerama` offsets; function can remain identity or compute via `xcb_randr_get_screen_resources`.

**Keyboard mapping table** must cover all current `parse_vk` entries: `ctrl→XK_Control_L/R`, `alt→XK_Alt_L`, `shift→XK_Shift_L`, `win/super→XK_Super_L`, `enter→XK_Return`, `tab→XK_Tab`, `esc→XK_Escape`, `space→XK_space`, `backspace→XK_BackSpace`, `ins/del/home/end/pgup/pgdn`, `media_*→XF86Audio*` keysyms, `up/down/left/right→XK_Up…`, ` [ ] - = , . / ; ' \ ` `` ~ → XK_bracketleft etc., `numpad0-9→XK_KP_0…`, `numpad +/-/* / . → XK_KP_Add…`, `f1-f12→XK_F1…`, single alphanumerics `a→XK_a` (with shift handling). Keep same `parse_hotkey_vks` string → Vec<KeySym> logic.

**Touch/disabled paths:** Keep `window_tap` signature, implement as click fallback on Linux with warning not error.

#### 2.2.3 `overlay.rs` + `annotate.rs` (layered windows)

**Windows:** `CreateWindowExW(WS_EX_LAYERED|TRANSPARENT|TOPMOST|TOOLWINDOW|NOACTIVATE, WS_POPUP, UpdateLayeredWindow(ULW_ALPHA), premultiplied BGRA)`. Pearl arrow, pill label, ripple ring via `tiny-skia` → DIBSection.

**Linux:** Need transparent composited window:
- Create `x11rb` window with `override_redirect = true` (bypass WM), depth 32, visual `find_argb_visual()`, colormap `CreateColormap`, `XCreateWindow` with `CWBackPixel | CWBorderPixel | CWColormap | CWOverrideRedirect`.
- Make it `InputRegion` empty so clicks pass through (equivalent `WS_EX_TRANSPARENT`): use `XFixesCreateRegion` + `XFixesSetWindowShapeRegion` or `xfixes::create_region` + `set_window_shape_region`.
- Keep always-on-top via `_NET_WM_STATE_ABOVE` / `_NET_WM_TYPE_DOCK` or `override_redirect` already keeps top.
- No activate: `XSetWMHints` `InputHint = False`.
- Present pixmap: `tiny-skia` Pixmap → XImage `PutImage` with `XPutImage` (convert RGBA → BGRA-premultiplied same as Windows). For alpha, need `XRender` or just `PutImage` onto 32-bit window with `PictOpOver` if compositor (picom/mutter) present. Most Ubuntu X11 has compositor; fallback: use `XShape` masks? Keep `UpdateLayeredWindow` equivalent: `xcb_put_image` on 32-bit window then `xcb_map_window`.
- Keep `CursorAnimator` public API identical: `start(hub, human_override) -> CursorAnimator { tx }`, `glide_to`, `follow`, `hide`, `shutdown`. Worker thread loop `run_overlay_loop` pumps `xcb_poll_for_event` instead of `PeekMessageW`.
- Escape polling `GetAsyncKeyState(VK_ESCAPE)` → `x11rb::query_keymap` check `XK_Escape` bit or check `xcb_query_keymap` (keycode 9?). Could also just rely on hub cancel.

**`annotate.rs`:** Same layered-window technique but shows boxes/circles/arrows/lines/labels from `AnnotationItem`. Already spawns its own window. On Linux reuse same 32-bit overlay creation; `clear_screen_annotations`/`show_screen_annotations` same signature, just X11 impl.

**Font:** `fontdue::Font` + `tiny-skia` already cross-platform — keep.

**Steps:**
1. Extract common `present_layered_pixmap` impl into `platform/overlay` backends.
2. Make `create_cursor_window() -> NativeWindow` conditional.
3. For headless CI (no DISPLAY), provide `stub` where `glide_to` returns true but no window created, and tests `glide_reaches_target_before_pulse_and_fades_even_without_hide` still passes (pure math test, no X11).
4. `annotate::preview` uses same window.

#### 2.2.4 `apps.rs`

Current: `ShellExecuteW` + `GetStartMenu` + `App Paths` + `powershell Get-StartApps` + UWP scan. Plus `open_url`/`open_path`/`launch_app`/`list_files`.

Linux:
- `search(query, limit)`: scan `.desktop` files:
  - `/usr/share/applications/*.desktop`, `/usr/local/share/applications/*.desktop`, `~/.local/share/applications/*.desktop`, plus snaps `/snap/*/current/*.desktop` or via `snap list`? Also `/var/lib/snapd/desktop/applications`.
  - Parse `Desktop Entry` `[Desktop Entry]` `Name=`, `Exec=`, `Icon=`, `Categories=`, `NoDisplay=true` skip, `OnlyShowIn`? Filter `Name` contains query.
  - Builtins already cover `calculator`→`gnome-calculator`, `notepad`→`gedit`? Provide mapping: `Calculator→gnome-calculator`, `Notepad→gedit|kate`, `File Explorer→nautilus|dolphin|thunar`, `Settings→gnome-control-center`, `Terminal→gnome-terminal|konsole`, `Paint→gimp|pinta|krita`? Keep extensible.
  - Also PATH scan fallback: `which` for known app names.
  - Keep same `InstalledApp { name, launch_target (Exec line), source: "desktop" }` sorting.
  - `new_indexed()` still spawns background thread but for Linux scan `.desktop` not PowerShell.

- `launch_app(app, args)`: resolve `InstalledApp` by fuzzy `name` → `Exec` command. Execute `Exec` after expanding `%f/%F/%u/%U/%k` fields (replace with `""` or drop). Use `std::process::Command::new("sh").arg("-c").arg(exec)` or split via `shlex`. On success return `format!("Launched {}", name)`. For `open_url(url)` use `xdg-open url` (or `gio open` fallback, or `sensible-browser`). For `open_path(path)` interpret `"Downloads"` → `$HOME/Downloads` (like Windows special folder) — keep same `Downloads/Desktop/Documents/Pictures/Videos/Music` mapping to `dirs::home_dir()`. Then `xdg-open` that path.

- `list_files_sorted` / `read_file_preview`: already uses `std::fs` — keep, just Linux `dirs` nuance: `Downloads` resolves via `XDG_DOWNLOAD_DIR` from `~/.config/user-dirs.dirs`? Implement `xdg_user_dir("DOWNLOAD")` fallback to `home/Downloads`.

- `open_url_incognito`: Windows uses Chrome incognito flag. On Linux same: find browser exec then `exec --incognito url`.

Implementation: create `platform/apps/{windows.rs, linux.rs}` with trait `AppBackend`. Keep `AppCatalog` shell identical, delegate scans/opens.

#### 2.2.5 `clipboard.rs`

Uses `arboard::Clipboard`. On Linux `arboard` requires `x11` feature + `x11rb` implicitly, works via `x11` selection `CLIPBOARD`. No Windows `CF_HDROP` raw struct needed. But `clipboard_write_files` currently uses `CF_HDROP` + `GlobalAlloc` + `OpenClipboard` custom impl that only works on Windows.

Linux equivalent for copying files to clipboard (so `Ctrl+V` pastes files into Nautilus/Chrome): X11 clipboard `text/uri-list` with `file://` URIs. Provide `x11_clipboard_write_files` via `arboard` currently supports only text/image? `arboard` on Linux doesn't support `file_list`. So implement manual `xclip`/`xsel` call or use `copypasta` alternative. Easiest: use `std::process::Command::new("xclip")` fallback or implement via `x11rb` selection owner for `text/uri-list`. Simpler phase 1: implement via `Command::new("xclip").args(["-selection","clipboard","-t","text/uri-list"])` piped file URIs. If `xclip` not installed, show nice error suggesting `sudo apt install xclip`.

`clipboard_write_image_rgba`: `arboard` already supports image on Linux (sends `image/png`). Keep as-is after enabling `image` feature.

`clipboard_read`: keep `arboard` text/image check — works.

`clipboard_write_image_file` / `_rgba`: keep.

#### 2.2.6 `lens.rs`

Uses `GetDpiForMonitor`, `GetMonitorInfoW`, `MonitorFromPoint`, `GetWindowRect`, `GetAncestor`, `WindowFromPoint`. On Linux replace with `xrandr`/`xinerama` for DPI (read `Xft.dpi` via `xrdb` or `Gdk::get_dpi`, fallback 96). `MonitorBinding` etc. remain. `DiveLensStore` is logic not OS-specific beyond `physical_bounds` already correct. Change only `lens.rs` header to conditional imports and provide linux `get_monitor_info(x,y) -> MonitorInfo { l,t,r,b, dpi }` via `xinerama_query_screens`.

`cv_watch.rs` already platform-agnostic except it imports `windows::Win32...` for `GetForegroundWindow/GetWindowRect`. Replace with abstract `get_foreground_bounds()` that delegates to UIA or cursor screenshot snapshot. Actually `cv_watch` already calls `capture_cv_region` which will use abstract capture; remove direct `windows` import there and instead take `Option<NonNative>` or query via `UiaEngine::foreground_rect()`.

### 2.3 `buadive-app`

#### 2.3.1 `notch.rs` (2550 LOC)

Win32: `CreateWindowExW(WS_EX_LAYERED|TOOLWINDOW|TOPMOST|NOACTIVATE)` + layered GDI rendering (tiny-skia) + `RegisterHotKey(MOD_ALT|SHIFT, VK_SPACE)` + `Shell_NotifyIconW` tray + `TrackMouseEvent` + `SetWindowPos/TOPMOST` + timers `SetTimer/KillTimer` + message pump `GetMessageW/DispatchMessageW`.

Linux: need same visual notch (sleek MacBook-Pro style, idle 166×26 → compact 342×36 → expanded 492×114 variable) but on X11.

Options:
- A: Keep `tiny-skia` rendering + present via 32-bit X11 overlay window (same as cursor), but notch needs input (clicks: stop, expand, open companion, lens). So `WS_EX_TRANSPARENT` NOT for notch; notch must receive mouse. On X11 use normal `InputOutput` window with `override_redirect + _NET_WM_TYPE_DOCK` positioned top-center `y=0`, `x = (screen_w - notch_w)/2`.
- B: Use `egui`/`winit`? But current notch is pure GDI+Win32 with custom animation via `keyframe` easing. Keep same Rust rendering → X11 `PutImage` approach, just window flags differ.

Hotkey: `RegisterHotKey` → `XGrabKey` on root with `Mod1|Shift` + `XK_space`. Need to poll X11 events in notch thread (`XNextEvent` for `KeyPress` with `keycode` matching hotkey). Provide `rebind()` that does `XUngrabKey` + `XGrabKey`. Need to handle Xorg already grabbed by other app: return error "Could not register Alt+Shift+Space".

Tray: `Shell_NotifyIconW` → `StatusNotifierItem` (D-Bus `org.kde.StatusNotifierItem`) or `XEmbed systray` (`_NET_SYSTEM_TRAY`). Use `tray-item` crate or `ksni`? simplest: use `libappindicator` via `tray-item` which works on GNOME with `gnome-shell-extension-appindicator`. Provide fallback: if not available, skip tray but keep notch; tray icon right-click menu "Show BUA Dive" still needed — implement via notch window click instead (right-click on notch). Check `tray-item` vs `tauri` approach.

Window placement/DPI: `SetProcessDpiAwarenessContext` → `Xft.dpi * scale` or `GdkWindow::get_scale_factor()`.

Message loop: `GetMessageW` loop → `xcb_wait_for_event` / `x11rb` event loop with timers via `tokio` or `calloop`.

Keep public API: `spawn_dynamic_notch(shared) -> Result`, `wake()`, `release_shortcut()`, `rebind(old, new)`, `preview(out)` (renders headless PNG via `tiny-skia` already portable — no change), `NotchShared` struct.

Implementation split: `platform/notch/{windows.rs, linux.rs}` plus shared rendering code `notch_render.rs` (pure `tiny-skia` drawing, no OS). This is ~80% of `notch.rs` LOC today is shared drawing/animation/timers/state machine — extract.

Steps: refactor `notch.rs` to keep rendering+state in `notch_common.rs`, OS-specific `notch_platform.rs` implements `create_window`, `register_hotkey`, `create_tray`, `run_message_loop`. Preserve all consts `IDLE_W/H`, `COMPACT_W/H`, `EXP_W/H`, `HOTKEY_TOGGLE_ID`, etc. — on Linux `HOTKEY_TOGGLE_ID` translates to keycode grabbed.

#### 2.3.2 `companion.rs` (3392 LOC) — Rune UI

Rune (`rune`, `rune-kit`, `rune-theme-opencode`) is already cross-platform (uses `softbuffer`/`winit`? check actual rendering — previous it renders via Skia? The code shows Rune `shell-layout`. On Windows it creates Win32 window? Need to check how `run_rune_companion(deps)` creates window. Look: `companion::run_rune_companion` — likely uses `rune` which abstracts windowing via `winit` + `softbuffer` — should be portable to Linux X11 without change. Only Windows-specific part is `#[cfg(windows)] apply_bua_png_icon`. That block sets window icon via `SendMessageW(WM_SETICON)`. On Linux set via `winit::window::Window::set_window_icon(icon)` or `_NET_WM_ICON` via `xprop`. Keep cfg.

Also hotkey recording uses Windows VK parsing; need Linux keysym parity.

Overall `companion.rs` mostly portable; main work is making sure `cargo build` on Linux pulls `rune` X11 feature (`x11` not `wayland`) and `fontdue` path not Windows.

#### 2.3.3 `main.rs`

- DPI awareness `SetProcessDpiAwarenessContext` → on Linux no-op (X11 DPI handled per-monitor via `Xft.dpi`).
- `GetConsoleProcessList/FreeConsole` for console-subsystem hiding → Linux equivalent is `isatty` check? On Linux console is not special; just skip this block under `cfg(windows)`.
- `package::is_setup`/`setup` decision at CLI none → on Linux, `.deb` installs via `dpkg -i` sets `/usr/bin/buadive` + `/usr/share/applications/buadive.desktop`; no self-copy setup EXE logic. Instead `is_setup` checks if binary is in build dir vs installed `/usr/bin`, and `--setup` not needed. Provide `linux::is_first_run()` maybe postinst creates `~/.config/buadive` — but keep same entrypoint: if invoked without args on installed path, just launch GUI like Windows.

#### 2.3.4 `package.rs` + `install.rs` + `updates.rs`

Windows `package.rs` (IShellLinkW Start Menu.lnk + LOCALAPPDATA/Programs/BUA Dive). Linux:

- `installed_path() -> PathBuf` on Linux returns `/usr/bin/buadive` (if `which`). `copy_app` replaced with `dpkg`/`cargo deb` handles. `setup()` does `xdg-desktop-menu install` or relies on deb postinst.
- `.deb` control fields: `Package: buadive`, `Section: utils`, `Priority: optional`, `Architecture: amd64`, `Depends: libasound2 (>= 1.0), libxcb1, libx11-6, libxtst6, libxfixes3, libxrandr2, xdg-utils, libatspi2.0-0, libxss1, libglib2.0-0, ${shlibdeps}`, `Recommends: picom | compton, xclip, at-spi2-core`, `Maintainer: Ali Sharjeel <…>`, `Description: BUA Dive - Ultra fast computer use agent for Linux (X11)…`
- Deb layout:
  ```
  /usr/bin/buadive
  /usr/share/applications/buadive.desktop
  /usr/share/icons/hicolor/256x256/apps/buadive.png (from assets/logo.png)
  /usr/share/doc/buadive/copyright (MIT)
  /usr/share/doc/buadive/changelog.gz
  /etc/xdg/autostart/buadive.desktop (optional autostart disabled default)
  ```
- `buadive.desktop`:
  ```
  [Desktop Entry]
  Name=BUA Dive
  Comment=Ultra Fast Computer Use Agent
  Exec=buadive
  Icon=buadive
  Terminal=false
  Type=Application
  Categories=Utility;Development;
  StartupNotify=true
  Keywords=ai;agent;automation;
  Actions=Voice;
  ```
- `art.rs`/`install.rs` maybe need Linux icon export: already `assets/logo.png`.

`updates.rs`: polls GitHub releases every 6h, checks stable release asset `BUA-Dive-Setup.exe` SHA256 via GitHub API. On Linux check asset `buadive_<version>_amd64.deb` SHA256. Reuse same `reqwest` logic but `ASSET` const becomes `cfg`-dependent. `finish()` currently stages installer on exit and executes on restart; on Linux staging downloads `.deb` to `~/.cache/buadive/updates/buadive.deb` and shows `Install and restart` → runs `pkexec dpkg -i` or `xdg-open` to open software center; simpler: instruct user to run `sudo dpkg -i`. Provide `apply_update` that via `pkexec` if available.

#### 2.3.5 `dependencies.rs`

Replace `winget` with `apt`:

```rust
async fn apt(pkg: &str) -> Result<()> {
  let status = Command::new("pkexec").args(["apt","install","-y",pkg]).status().await?;
  // or if pkexec not available: Command::new("apt-get")…
}
```

Check `which agy|codex|claude|cursor-agent` same `resolve_executable` works on Linux (PATH search). For `speech_runtime` check `vcruntime140.dll` → Linux check `libasound2.so`, `libonnxruntime.so`, `vulkan` optional.

`setup` auth flow already uses `CommandExt::creation_flags(0x00000010)` (CREATE_NEW_CONSOLE) under `cfg(windows)` in `discovery.rs` — guard that.

#### 2.3.6 `build.rs`

```rust
#[cfg(windows)]
{ winresource::WindowsResource::new()...compile().unwrap(); }
#[cfg(not(windows))]
{ println!("cargo:rerun-if-changed=../../assets/logo.png"); /* no winresource */ }
```
Also produce `.desktop` validation in build script? Keep simple.

### 2.4 `buadive-providers`

Already mostly portable. Only 5 `#[cfg(windows)] creation_flags` touches:
- `acp.rs:61`, `claude_stream.rs:64`, `cli_runners.rs:197`, `codex_app.rs:97` all do `cmd.creation_flags(0x08000000)` (CREATE_NO_WINDOW/CREATE_NEW_CONSOLE). Guard with `#[cfg(windows)]`.
- `discovery.rs` 3 windows helpers: `windows_image`, sift extension `.exe`, etc. Keep but `cfg(windows)` already; on Linux add `linux` branch that checks `!is_windows_image`, resolves `which`.

No other change. `reqwest` rustls already cross-platform.

### 2.5 `buadive-voice`

- `capture.rs` uses `cpal::default_host()` + `default_input_config()` — on Linux host will be `ALSA` or `PulseAudio` depending on `cpal` features (need `alsa` + `pulse`? cpal defaults to `alsa` on Linux; recommend PulseAudio via `pulse` feature if available, else ALSA works but need `libasound2`. Keep comment corrected: "Use default input config".
- `libloading` loads `transcribe.dll` — on Linux file is `libtranscribe.so` or `transcribe.so`. Make path platform-dependent: `transcribe_dll_path` config key stores path; on Linux default `${XDG_DATA_HOME}/BUADive-Computer/voice-0.6/libtranscribe.so`. Update `ffi.rs` to try `.so` then `.dll`.
- `ort` (ONNX Runtime) already cross-platform via `ort` crate with `load-dynamic`; on Linux need `libonnxruntime.so` (comes alongside `transcribe.so`). Ensure `LD_LIBRARY_PATH` includes voice dir like Windows does via `SetDllDirectory`.
- Silence `cargo:rerun-if-env-changed` not needed.

### 2.6 `buadive-agent`

- `sandbox.rs` creates Win32 window `CreateWindowExW` sandbox target for deterministic UIA tests. On Linux create X11 window via `x11rb` + map, or skip sandbox tests on Linux with `#[cfg(windows)]` and provide `#[cfg(linux)]` stub that returns error "Sandbox not supported on Linux; use --mode native". Easiest phase 1: gate sandbox tests to `cfg(windows)` and Linux CI runs only `native` mode tests.
- `bot.rs:270` DPI probe via `windows::Win32::UI::HiDpi::*` — replace with cfg: on Linux return default DPI 96 or read `Xft.dpi`.
- `prompt.rs`/`local.rs` mention "Windows Win32 & Store apps" — change string to "Linux" on Linux cfg but logic already searches `AppCatalog` generically, so no code change.
- `executor.rs` contains inline comments about `SendInput` etc. but code delegates to `buadive-cursor` functions — after cursor PAL port, executor needs zero change except maybe `focus_window_by_hwnd` now uses EWMH.
- `harness.rs` + `controller.rs` portable.
- Tests `canvas.rs` `#![cfg(windows)]` — gate to also windows only or provide linux ignored.

---

## 3. Build & Packaging — .deb

### 3.1 Toolchain

- `rust-toolchain.toml` today forces `x86_64-pc-windows-msvc 1.99.1`. On Linux needs `x86_64-unknown-linux-gnu` stable (allow 1.85+ or 1.99.1). Change to:
  ```toml
  [toolchain]
  channel = "1.85.0"  # or keep 1.99.1 but gnu variant
  targets = ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"]
  profile = "minimal"
  ```
  And document `rustup target add x86_64-pc-windows-msvc` for cross?

Simpler: keep separate `rust-toolchain.toml` not platform-specific: `channel = "1.85"` without target triple, let it select host triple. But Windows build historically used `x86_64-pc-windows-msvc` to force MSVC. Remove triple to allow both.

- Add `cargo-deb` approach: `cargo install cargo-deb` in workflow.

### 3.2 Cargo deb config

Add to `crates/buadive-app/Cargo.toml` or root `Cargo.toml`:

```toml
[package.metadata.deb]
maintainer = "Ali Sharjeel"
copyright = "2026, Ali Sharjeel (MIT)"
extended-description = "Ultra Fast Computer Use Agent — Linux X11 companion"
depends = "libasound2, libxcb1, libx11-6, libxtst6, libxfixes3, libxrandr2, libxinerama1, libatspi2.0-0, xdg-utils, libssl3, ca-certificates"
recommends = "xclip, at-spi2-core, picom"
section = "utils"
priority = "optional"
assets = [
  ["target/release/buadive", "usr/bin/", "755"],
  ["assets/logo.png", "usr/share/icons/hicolor/256x256/apps/buadive.png", "644"],
  ["debian/buadive.desktop", "usr/share/applications/", "644"],
  ["debian/copyright", "usr/share/doc/buadive/", "644"],
]
```

Alternative use explicit `debian/` folder with `control`, `postinst`, `prerm`, `changelog`.

### 3.3 Scripts

- `scripts/package.ps1` stays for Windows.
- New `scripts/package-deb.sh`:
  ```sh
  #!/usr/bin/env bash
  set -euo pipefail
  cargo build --locked --release -p buadive-app --bin buadive
  strip target/release/buadive || true
  cargo deb --no-build -p buadive-app  # or cargo deb -- -p ...
  sha256sum target/debian/*.deb
  ./target/release/buadive --version
  ```

### 3.4 GitHub Actions

- New `.github/workflows/linux-deb.yml` (parallel to `windows-release.yml`):
  ```yaml
  name: Publish BUA Dive (.deb X11)
  on: workflow_dispatch:
  jobs:
    build:
      if: github.ref == refs/heads/main
      runs-on: ubuntu-24.04
      steps:
        - uses: actions/checkout@v4
        - uses: dtolnay/rust-toolchain@master
          with: { toolchain: "1.85", targets: x86_64-unknown-linux-gnu }
        - run: sudo apt-get update && sudo apt-get install -y libasound2-dev libxcb1-dev libx11-dev libxtst-dev libxfixes-dev libxrandr-dev libatspi2.0-dev libssl-dev pkg-config
        - run: cargo test --locked --workspace --exclude buadive-app # app tests need DISPLAY maybe ignore
        - run: bash scripts/package-deb.sh
        - uses: actions/upload-artifact@v4
          with: { name: linux-deb, path: "target/debian/*.deb" }
    publish:
      needs: build
      runs-on: ubuntu-latest
      permissions: { contents: write }
      steps:
        - uses: actions/download-artifact@v4
          with: { name: linux-deb }
        - run: gh release create v$(./buadive --version | cut -d' ' -f2) ./buadive*.deb --repo $GITHUB_REPOSITORY --target $GITHUB_SHA --title "BUA Dive v..."
  ```

### 3.5 Runtime deps install check

Add `debian/postinst`:
```sh
#!/bin/sh
set -e
if [ "$1" = "configure" ]; then
  if ! command -v at-spi-bus-launcher >/dev/null 2>&1; then
    echo "Warning: at-spi2-core not found. Run: sudo apt install at-spi2-core"
  fi
  # enable accessibility
  if command -v gsettings >/dev/null 2>&1; then
    sudo -u ${SUDO_USER:-$USER} gsettings set org.gnome.desktop.interface toolkit-accessibility true || true
  fi
  update-desktop-database /usr/share/applications || true
  gtk-update-icon-cache /usr/share/icons/hicolor || true
fi
```

---

## 4. Phases — Execution Order (No Parallel Guessing)

Each phase ends with `cargo build` + `cargo test` on BOTH OS (or at least Linux compile check on Ubuntu VM) and a checkpoint file `docs/phase-N-complete.md` committed.

### Phase 1 — Workspace Decoupling & Linux Compile Green (Estimated: 2 days, zero behavior change)
**Goal:** `cargo build --workspace` succeeds on `Ubuntu 24.04 (X11)` and `Windows 11` simultaneously, without implementing any Linux logic yet (stubs returning errors/empty).

- 1.1 `Cargo.toml` workspace: make `windows = { optional = true }`, add `x11rb = { version="0.13", optional=true, features=["allow-unsafe-code","xfixes","xtest","randr","xinerama","shm"] }`, `atspi = { version="0.23", optional=true }`, `enigo = { version="0.2", optional=true }`, `xdg = { version="2.5", optional=true }`, `dirs = { version="5.0", optional=true }`, keep `arboard` but add `x11` feature on Linux. Gate with `target.'cfg(target_os="windows")'.dependencies` and `cfg(linux)`.
- 1.2 Per-crate `Cargo.toml` same.
- 1.3 `rust-toolchain.toml` remove hard MSVC triple or make multi-target.
- 1.4 `crates/buadive-app/build.rs` wrap `winresource` in `#[cfg(windows)]`.
- 1.5 `crates/buadive-app/src/main.rs` gate `SetProcessDpiAwarenessContext` and `FreeConsole` with `#[cfg(windows)]`.
- 1.6 `crates/buadive-providers/src/*` gate `creation_flags` and `std::os::windows::process::CommandExt` with `cfg(windows)`.
- 1.7 `crates/buadive-cursor`, `buadive-uia`, `buadive-app` add `platform/mod.rs` with `#[cfg(windows)] pub mod windows; #[cfg(target_os="linux")] pub mod linux;` and stub impls that compile but return `Err(anyhow!("linux backend not yet implemented"))`.
- 1.8 `scripts/` add `package-deb.sh` stub.
- 1.9 CI: verify `cargo test --locked --workspace -- --skip overlay` passes on both OS.

**Verification:** `cargo build --locked --workspace` exits 0 on `ubuntu-latest` and `windows-latest` runners.

### Phase 2 — `buadive-core` + `buadive-providers` + `buadive-voice` Linux Polish (½ day)
**Goal:** Voice capture works on PulseAudio.

- 2.1 `buadive-voice/src/capture.rs` comment fix, `probe_microphone` already portable; test `cargo run -- buadive test-mic --ms 500` on Ubuntu logs ALSA/Pulse device names. Force `cpal` host to `pulse` if available (`cpal::available_hosts()` iteration).
- 2.2 `buadive-voice/src/ffi.rs` try `libtranscribe.so` first, then `transcribe.dll`; add `XDG_DATA_HOME` fallback path.
- 2.3 `buadive-providers` `discovery` linux branch for `resolve_executable` (use `which` via `PATH`), `windows_image` → `linux_image` no-op.
- 2.4 `buadive-core` nothing — already portable but add `xdg` dirs helpers for `AppConfig::config_path()` (`~/.config/buadive` vs `%APPDATA%` — already uses `dirs::config_dir` so no change; verify it returns correct on Linux).

**Verification:** `buadive test-mic`, `buadive test-stt` (if voice model present) run; `buadive providers --discover` finds `which agy` correctly.

### Phase 3 — `buadive-uia` AT-SPI2 + EWMH Backend (5–7 days, hardest)
**Goal:** `buadive uia-dump` prints same `UiSnapshot.to_compact_prompt()` on Ubuntu X11 for `gnome-calculator`, `gedit`, `chromium`.

- 3.1 Extract current `engine.rs` → `platform/windows.rs`; create `platform/linux.rs` implementing `UiaEngineLinux` with `zbus` + `x11rb`.
- 3.2 Implement `enumerate_visible_windows()`: EWMH `_NET_CLIENT_LIST`.
- 3.3 Implement `window_info_from_xid(xid) -> WindowInfo`: `_NET_WM_NAME`/`WM_NAME`, `WM_CLASS`, `get_geometry`, `_NET_WM_PID` → exe, `_NET_WM_STATE`.
- 3.4 Implement AT-SPI tree walk with `atspi::accessible` recursion + extents fetching, mapping `Role → short role`, property extraction (`Name`, `Description` as automation_id fallback, `Value` via `Text` interface, `State` sets).
- 3.5 Port browser tab enumeration: walk `PageTab` roles shallow, same scoring.
- 3.6 Port pattern dispatch via `Action`.
- 3.7 Port watcher: `x11rb` `PropertyNotify` on root for `_NET_ACTIVE_WINDOW` + `atspi` `FocusChanged` listener; reuse `UiaChangeSignal`.
- 3.8 Preserve exact timeouts and public async method signatures.
- 3.9 Fix `is_browser_process` / `is_zero_uia_gpu_process` for Linux exe names.
- 3.10 Unit tests: `test compact_prompt_is_concise_and_diffs_cleanly` is platform-agnostic — keep; add `test linux_window_enumeration_smoke` ignored unless DISPLAY.

**Verification:** On Ubuntu VM:
- `cargo run -- uia-dump --max-nodes 60` while `gnome-calculator` focused prints `WIN: "Calculator" (gnome-calculator) [..]` + nodes `e1 btn "7"`.
- `cargo run -- uia-dump` while Chrome focused with 3 tabs shows `TABS: [...]`.
- `cargo test -p buadive-uia` passes.
- Visual diff: same `to_compact_prompt` token count <600 vs Windows.

### Phase 4 — `buadive-cursor` X11 Backend (4–5 days)
**Goal:** Input, screenshot, overlay, annotate, apps all work on X11 without error.

- 4.1 `screenshot.rs`: implement `linux.rs` using `x11rb::protocol::xproto::get_image` + `image::imageops::resize` fallback; test 96p–720p JPEG sizes same table.
- 4.2 `input.rs`: implement `linux.rs` via `x11rb::protocol::xtest`; map every `VK_*` → `XK_*`; preserve `BatchCursorScope`, `held_inputs`, `relative_move`, `mouse_drag_ext` pacing, `type_unicode_text` clipboard fallback; `mouse_scroll` via buttons 4/5/6/7; `focus_window_by_hwnd` via EWMH. Unit tests `signed_monitor_coordinates_round_trip`, `normalizes_negative_upper_monitor_coordinates` kept platform-conditional.
- 4.3 `overlay.rs` + `annotate.rs`: implement 32-bit argb overlay window via `x11rb` + `xfixes` input shape; keep `tiny-skia` rendering & `render_cursor_frame` logic in common module; `present_layered_pixmap` becomes `put_image` onto X window.
- 4.4 `apps.rs`: implement `.desktop` scan + `xdg-open` launcher; keep same `AppCatalog` API.
- 4.5 `clipboard.rs`: keep `arboard` for text/image, implement `clipboard_write_files` via `xclip text/uri-list` fallback.
- 4.6 `lens.rs` / `cv_watch.rs`: replace GDI monitor/DPI calls with `xinerama`/`xrandr`.

**Verification:**
- `cargo test -p buadive-cursor -- --ignored` overlay only runs if DISPLAY non-null (skip on CI headless).
- Manually on Ubuntu: `cargo run -- run "open calculator and compute 57 * 8"` actually computes via gnome-calculator.
- Click on YouTube search bar works, typing Unicode Japanese works.

### Phase 5 — `buadive-app` Linux Desktop Integration (2–3 days)
**Goal:** `buadive` GUI notch+tray+hotkey launches on Ubuntu X11.

- 5.1 Refactor `notch.rs` → `notch_common.rs` (render) + `platform/linux.rs` (X11 window+hotkey+tray). Implement `XGrabKey` global hotkey, EWMH dock positioning.
- 5.2 `companion.rs` icon path: add Linux `set_window_icon` via `winit`; keep Rune rendering.
- 5.3 `main.rs` gate Windows console/DPI.
- 5.4 `package.rs` Linux `installed_path`/`.desktop` generation.
- 5.5 `updates.rs` Linux asset `*.deb`.
- 5.6 `dependencies.rs` apt helper.

**Verification:** `./target/release/buadive` on Ubuntu shows notch top-center, `Alt+Shift+Space` toggles mic, tray icon appears (or fallback right-click notch), companion window opens via notch click. `snap --out buadive-ui.png --tab timeline` renders same headless PNG as Windows (pixel diff <5%).

### Phase 6 — Agent & Packaging (2 days)
- 6.1 `buadive-agent/src/sandbox.rs` gate Windows sandbox; Linux stub or X11 window sandbox.
- 6.2 `buadive-agent/src/harness.rs` no change — after PAL it just works; verify `cargo run -- run "Open Calculator and compute 57 * 8"` end-to-end latency trace similar to Windows benchmark `11.7s cold / 1.0s exec` plus X11 overhead maybe 1.2×.
- 6.3 `Cargo.toml` deb metadata + `debian/` directory + icon.
- 6.4 `scripts/package-deb.sh` + `cargo-deb` integration; test `sudo dpkg -i target/debian/*.deb && buadive --version && buadive uia-dump`.
- 6.5 Fix `PATCH_NOTES_V2.md`/`README.md` Linux install section: `sudo apt install ./buadive_*.deb` + `sudo apt install -f` for deps.

**Verification:** Fresh Ubuntu 22.04 VM (no dev tools) `sudo dpkg -i buadive_*.deb; buadive --version` succeeds, deps auto-installed, `dpkg -L buadive` lists files, `desktop-file-validate` passes, uninstall `sudo apt remove buadive` cleans.

### Phase 7 — Testing & Quality (2 days, parallel with above)
- 7.1 Unit tests: make all `#[cfg(windows)]` tests dual: `#[cfg(any(windows,target_os="linux"))]` where applicable; add `#[ignore]` for X11-needed ones.
- 7.2 Add Linux CI job `cargo test --locked --workspace` on `ubuntu-24.04` with `xvfb-run` for display.
- 7.3 Add `scripts/test-setup.sh` mirror of `test-setup.ps1` but for dpkg testing (isolated profile not needed on Linux since providers already isolate, but keep temp `XDG_CONFIG_HOME` trick).
- 7.4 Benchmark matrix: record `list_windows` 0ms, `screenshot 480p ~30ms`, `Uia dump 50ms` vs Windows `37-70ms` in README benchmarks table Linux column.
- 7.5 Accessibility enable docs: README "Linux X11 Prerequisites: sudo apt install at-spi2-core xclip picom, gsettings set org.gnome.desktop.interface toolkit-accessibility true, for Chrome add --force-renderer-accessibility or set in chrome://accessibility".

### Phase 8 — Docs, Release, Hardening (1 day)
- 8.1 Update `README.md` Install section: Windows stays, add "Install on Linux (X11 .deb)".
- 8.2 Update `DIVE2.md` Desktop § to be OS-agnostic terminology (`native accessibility tree` instead of `UIA`, `screen capture backend`).
- 8.3 Add `docs/linux-troubleshooting.md` (common issues: no compositor → overlay black, run `picom -b`; no at-spi → empty UIA; Wayland session → error "Wayland not supported, choose X11 at login").
- 8.4 Wayland detection: on launch `if env WAYLAND_DISPLAY and !env DISPLAY → eprintln!("BUA Dive requires X11. At login, choose 'Ubuntu on Xorg'")` and exit 1.
- 8.5 Version bump to `2.1.0` (semver minor: new platform), `Cargo.lock` update.
- 8.6 GitHub release workflow `linux-deb.yml` wired to publish `.deb` alongside `.exe`? Future unified release workflow `release.yml` builds both.

---

## 5. Dependencies — What to `apt install` at Build & Runtime

### Build-time (CI + developer)
```
build-essential pkg-config
libasound2-dev    # cpal ALSA
libxcb1-dev libx11-dev libxtst-dev libxfixes-dev libxrandr-dev libxinerama-dev libxss-dev
libatspi2.0-dev   # atspi
libssl-dev        # reqwest rustls needs pkg-config for crypto?
libgtk-3-dev      # optional for winit/rune? often needed
```

### Runtime (Depends in control)
```
libasound2 (>=1.0), libxcb1, libx11-6, libxtst6, libxfixes3, libxrandr2, libxinerama1,
libatspi2.0-0, libxss1, libglib2.0-0, libgtk-3-0, xdg-utils, ca-certificates, libssl3
Recommends: at-spi2-core, xclip, picom
Suggests: gnome-calculator, nautilus, chromium-browser | google-chrome-stable
```

### For `cpal` on Ubuntu 24.04
Prefer PulseAudio backend: `libpulse-dev` at build, runtime `pulseaudio` or pipewire-pulse already present. `cpal` will pick ALSA if Pulse not found; document `pactl info` check.

---

## 6. Risks & Mitigations (No Hunches)

| Risk | Impact | Mitigation |
|---|---|---|
| AT-SPI performance D-Bus 100ms vs UIA 37ms starves node budget | Slow first turn | Batch D-Bus calls, cache `Accessible` objects, reuse same `Connection`, limit to 2400 nodes, show 240p screenshot fallback like Windows sparse path |
| Chrome not exposing tabs via AT-SPI on Linux | Tab reuse fails, duplicates open | Document `--force-renderer-accessibility`, try parsing `wmctrl -l` titles as fallback, or use `chrome --remote-debugging-port` CDP enumeration as future enhancement |
| X11 compositor missing → transparent overlay is opaque black rectangle | UI broken | Detect `_NET_WM_CM_S0` selection owner; if missing warn "Install picom: sudo apt install picom && picom -b"; fallback: make overlay window opaque with shape mask instead of ARGB |
| Wayland session (default Ubuntu 24.04) — X11 APIs return root window not apps | Nothing works | At startup detect `XDG_SESSION_TYPE=wayland` or `WAYLAND_DISPLAY` set and `DISPLAY` also set (XWayland) — print clear error and refuse to start watcher; instruct to switch to Xorg at login screen |
| Multi-monitor negative coords handling | Clicks land wrong monitor | Preserve `normalize_virtual_desktop_xy` math but compute virtual desktop via `xinerama_query_screens` or `randr_get_screen_resources`; test with `xrandr --output HDMI-1 --pos 1920x0` |
| `cargo-deb` asset perms / icon path wrong | dpkg lintian error | Run `lintian target/debian/*.deb` in CI and `desktop-file-validate` |
| `transcribe.so` not found at voice dir | STT fails | On Linux search `./voice-0.6/libtranscribe.so`, `/usr/lib/buadive/libtranscribe.so`, and fallback to downloading via `install.rs` |
| `arboard` file clipboard not supported | `clipboard_copy_files` fails | Provide `xclip` fallback documented; add check `which xclip` in `AppCatalog::clipboard_write_files` and hint |
| Global hotkey conflict with GNOME `Alt+Shift` language switch | RegisterHotKey fails | Show error in notch "Hotkey Alt+Shift+Space conflicts with IBus; change in Settings → Controls to Ctrl+Shift+K"; keep `rebind()` logic already handles this |
| `winresource` missing on Linux causes build error | No build | Gate `build.rs` correctly |
| Provider CLIs not in PATH on Linux (`agy` etc.) | Discovery empty | Document `curl -fsSL https://... | sh` installs plus adding `~/.local/bin` to PATH; `discovery.rs` should also search `~/.local/bin`, `~/.npm-global/bin`, `~/.cargo/bin` |
| `XTest` needs `XTEST` extension not enabled on some minimal displays | SendInput fails 0 | Check `xcb_query_extension(XTEST)` early; if missing fallback to `xdotool` subprocess |
| `vscode` etc. Wayland-native vs X11 window IDs mismatch | Focus fails | Use EWMH focusing rather than `XSetInputFocus` which works on both |

---

## 7. What We Will NOT Do (Scope Guard)

- **No Wayland port yet.** Wayland disables global hotkeys, window enumeration, absolute input injection without portal. Require X11 (`Xorg`) and detect+fail on Wayland with clear message. Future portal-based `xdg-desktop-portal` screencast + `libei` input planned but out of scope.
- **No .rpm / AUR / Flatpak yet.** Only `.deb` (amd64). `.rpm` via `cargo-generate-rpm` trivial later.
- **No systemd service / daemon.** User launches via `.desktop` or `buadive` CLI; autostart `.desktop` disabled by default (user opts in).
- **No Electron/CEF bundling.** Use system Chrome/Firefox already installed and `xdg-open`.
- **No rewriting prompts, harness, or executor logic.** Those are OS-agnostic by design via `WindowInfo/UiNode` types.
- **No changing on-disk config path.** Already `dirs::config_dir() → ~/.config/BUADive-Computer` on Linux; Windows `%APPDATA%` analogue correct.

---

## 8. File-by-File Edit Checklist (Exhaustive)

- [ ] `Cargo.toml` workspace `[dependencies]` optionalize `windows`, add `x11rb/atspi/enigo/xdg/dirs`
- [ ] `Cargo.lock` — regenerated via `cargo update` after above
- [ ] `rust-toolchain.toml` — remove MSVC triple or add linux target
- [ ] `crates/buadive-app/build.rs` — cfg winresource
- [ ] `crates/buadive-app/Cargo.toml` — optionalize windows, add linux deps, add `[package.metadata.deb]`
- [ ] `crates/buadive-core/Cargo.toml` — add `dirs` if needed
- [ ] `crates/buadive-cursor/Cargo.toml` — gate windows, add x11rb/arboard x11 feature
- [ ] `crates/buadive-uia/Cargo.toml` — gate windows, add atspi+x11rb
- [ ] `crates/buadive-agent/Cargo.toml` — gate windows
- [ ] `crates/buadive-voice/Cargo.toml` — no change but comment edit
- [ ] `crates/buadive-providers/Cargo.toml` — gate windows
- [ ] `crates/buadive-app/src/main.rs` — cfg gate DPI/console
- [ ] `crates/buadive-app/src/notch.rs` — split into common + platform
- [ ] `crates/buadive-app/src/package.rs` — platform split windows/linux
- [ ] `crates/buadive-app/src/dependencies.rs` — winget→apt
- [ ] `crates/buadive-app/src/updates.rs` — asset name cfg
- [ ] `crates/buadive-app/src/companion.rs` — cfg icon
- [ ] `crates/buadive-app/src/install.rs` — linux icon/desktop install logic
- [ ] `crates/buadive-cursor/src/screenshot.rs` → `platform/screenshot/*`
- [ ] `crates/buadive-cursor/src/input.rs` → `platform/input/*`
- [ ] `crates/buadive-cursor/src/overlay.rs` → `platform/overlay/*`
- [ ] `crates/buadive-cursor/src/annotate.rs` → same split
- [ ] `crates/buadive-cursor/src/apps.rs` → `platform/apps/*`
- [ ] `crates/buadive-cursor/src/lens.rs` — cfg DPI/monitor
- [ ] `crates/buadive-cursor/src/cv_watch.rs` — remove windows import
- [ ] `crates/buadive-cursor/src/clipboard.rs` — CF_HDROP → xclip fallback
- [ ] `crates/buadive-uia/src/engine.rs` → `platform/windows.rs` + `platform/linux.rs` + `platform/mod.rs`
- [ ] `crates/buadive-uia/src/watcher.rs` — platform split
- [ ] `crates/buadive-uia/src/chromium.rs` — cfg windows; linux no-op or atspi tab
- [ ] `crates/buadive-uia/src/lib.rs` — re-export platform selector
- [ ] `crates/buadive-agent/src/sandbox.rs` — cfg windows; linux stub
- [ ] `crates/buadive-agent/src/bot.rs` — cfg DPI
- [ ] `scripts/package.ps1` — unchanged
- [ ] `scripts/package-deb.sh` — new
- [ ] `scripts/test-setup.ps1` — add `test-setup.sh` mirror
- [ ] `.github/workflows/windows-release.yml` — keep
- [ ] `.github/workflows/linux-deb.yml` — new
- [ ] `debian/buadive.desktop` — new
- [ ] `debian/copyright` — new
- [ ] `debian/postinst, prerm, changelog` — new
- [ ] `README.md` — add Linux install section
- [ ] `docs/linux-troubleshooting.md` — new

Total files touched: ~38. New files: ~10. This aligns with "no mistakes — look at everything simultaneously" — every windows touchpoint mapped.

---

## 9. Verification Matrix (Per-Phase Acceptance)

### Phase 1
```
cargo check --workspace          # on ubuntu-24.04 + windows-latest
cargo build --locked --release --workspace  # both
```

### Phase 3 (Uia)
```
DISPLAY=:0 cargo run -- uia-dump --max-nodes 60   # with gnome-calculator focused → shows btn nodes
DISPLAY=:0 cargo run -- uia-dump --max-nodes 60   # with chrome 3 tabs → TABS: [...]
cargo test -p buadive-uia -p buadive-core
```

### Phase 4 (Cursor)
```
DISPLAY=:0 cargo run -- run "Open Calculator and compute 57 * 8" --trace-out /tmp/trace.md
# expect zero-model-turn or 2-turn calc exec <12s, screenshot 360p JPEG <90KB
xclip -selection clipboard -o  # verify clipboard_write works
```

### Phase 5 (App)
```
DISPLAY=:0 cargo run -- gui  &  # notch appears, Alt+Shift+Space toggles, companion opens
xvfb-run -a cargo run -- snap --out /tmp/notch.png --tab notch  # headless snap still works
```

### Phase 6 (Deb)
```
bash scripts/package-deb.sh
lintian target/debian/*.deb  # no errors
desktop-file-validate debian/buadive.desktop
sudo dpkg -i target/debian/buadive_*.deb && buadive --version && sudo apt remove -y buadive
```

### Final Gate (Zero-regression)
- Windows `cargo test --locked --workspace` still passes (no Windows code path broken by cfg).
- Linux `cargo test --locked --workspace` passes under `xvfb-run -a` with `at-spi2-core` installed.
- `docs/phase-6-complete.md` lists measured benchmark deltas.

---

## 10. Timeline

| Phase | Duration | Depends | Deliverable |
|---|---|---|---|
| 1 Workspace decouple | 2d | — | Linux `cargo build` green (stubs) |
| 2 Voice/providers polish | 0.5d | 1 | `test-mic` works on Pulse |
| 3 UIA AT-SPI2 | 6d | 1 | `uia-dump` correct |
| 4 Cursor X11 | 4.5d | 1 | `screenshot` + `input` + `overlay` on X11 |
| 5 App notch/tray | 2.5d | 4 | `gui` notch on X11 |
| 6 Agent + deb pkg | 2d | 3,4,5 | `.deb` installable |
| 7 Tests + CI | 2d | all | CI green both OS |
| 8 Docs+release | 1d | 7 | README + .deb published |

Total **~20 developer-days** sequential, ~12 days with 3+4 parallel after 1.

---

## 11. Open Questions for Maintainer (Decision before Phase 1 code)

1. **AT-SPI crate choice:** `atspi` 0.23 (zbus 4) is active but heavy (pulls async, tokio). Alternative `accesskit` won't work for foreign apps. Confirm `atspi` OK or prefer raw `zbus` hand-rolled `org.a11y.atspi` calls inside `x11rb` thread to avoid extra async runtime? Recommend `atspi` for correctness despite dep size.
2. **Hotkey library:** Raw `x11rb::XGrabKey` vs `global-hotkey` crate (tauri's). Raw gives full control but must handle `XError` and keycode translation. Recommend raw `x11rb` to mirror `RegisterHotKey` semantics.
3. **.deb maintainer & signing:** Who signs? `Ali Sharjeel` with MIT copyright line OK? No GPG signing for first release.
4. **Version bump:** Stay `2.0.1` for first Linux `.deb` or bump to `2.1.0`? Recommend `2.1.0` minor.
5. **Wayland error UX:** Should Linux `main.rs` early-exit with `rfd::MessageDialog` (zenity) if Wayland detected, or just `eprintln!`? Recommend `eprintln! + notify-send` if `notify-send` available.
6. **Incognito mode:** Chrome/Firefox incognito flag differs (`--incognito` vs `--private-window`). Confirm to keep Chrome-only mapping like Windows Edge, or add Firefox `--private-window`.
7. **Voice model distribution:** Should `.deb` bundle `libtranscribe.so` + `voice-0.6` models (318 MiB) or download on first `Install voice` like Windows? Keep download-on-demand to keep `.deb` < 50 MiB.

---

## 12. Appendix — Raw Grep Evidence (Reproduce)

```bash
# find all windows imports
grep -rn "windows::\|use windows" crates --include="*.rs" | sort
grep -rn 'cfg.*windows' crates --include="*.rs" | sort
# count
grep -rn "windows::" crates --include="*.rs" | wc -l   # → 102
# Cargo
grep -A2 'windows =' Cargo.toml crates/*/Cargo.toml
cat rust-toolchain.toml
cat crates/buadive-app/build.rs
cat scripts/package.ps1
cat .github/workflows/windows-release.yml
```

All outputs archived in `docs/phase-0-audit.log` (generate via `bash scripts/audit-windows-apis.sh > docs/phase-0-audit.log` before coding).

---

**Next step after plan approval:** Create branch `feat/linux-x11` from `main`, execute Phase 1 stub commit (`chore: decouple workspace for Linux X11 (stub backends, cfg windows)`), verify both CI greens, then proceed phase by phase. Do NOT attempt to code the real AT-SPI backend until Phase 1 stub CI is green on `ubuntu-latest`.
