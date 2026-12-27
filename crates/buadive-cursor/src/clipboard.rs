#[cfg(target_os = "windows")]
include!("clipboard_win.rs");
#[cfg(target_os = "linux")]
include!("clipboard_linux.rs");
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
include!("clipboard_linux.rs");
