#[cfg(target_os = "windows")]
include!("input_win.rs");
#[cfg(target_os = "linux")]
include!("input_linux.rs");
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
include!("input_linux.rs");
