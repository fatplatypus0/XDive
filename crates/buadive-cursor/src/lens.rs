#[cfg(target_os = "windows")]
include!("lens_win.rs");
#[cfg(target_os = "linux")]
include!("lens_linux.rs");
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
include!("lens_linux.rs");
