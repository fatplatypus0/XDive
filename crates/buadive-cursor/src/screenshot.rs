#[cfg(target_os = "windows")]
include!("screenshot_win.rs");
#[cfg(target_os = "linux")]
include!("screenshot_linux.rs");
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
include!("screenshot_linux.rs");
