#[cfg(target_os = "windows")]
include!("companion_win.rs");
#[cfg(target_os = "linux")]
include!("companion_linux.rs");
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
include!("companion_linux.rs");
