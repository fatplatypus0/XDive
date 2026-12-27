#[cfg(target_os = "windows")]
include!("notch_win.rs");
#[cfg(target_os = "linux")]
include!("notch_linux.rs");
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
include!("notch_linux.rs");
