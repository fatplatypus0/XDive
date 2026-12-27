#[cfg(target_os = "windows")]
include!("bot_win.rs");
#[cfg(target_os = "linux")]
include!("bot_linux.rs");
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
include!("bot_linux.rs");
