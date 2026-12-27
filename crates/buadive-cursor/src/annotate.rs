#[cfg(target_os = "windows")]
include!("annotate_win.rs");
#[cfg(target_os = "linux")]
include!("annotate_linux.rs");
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
include!("annotate_linux.rs");
