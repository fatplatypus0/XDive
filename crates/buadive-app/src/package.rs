//! Platform-specific install / setup.
//! Windows: per-user `%LOCALAPPDATA%\Programs\BUA Dive\buadive.exe` + Start Menu .lnk
//! Linux:   system `/usr/bin/buadive` via .deb + `/usr/share/applications/buadive.desktop`
use anyhow::{Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
#[cfg(target_os = "windows")]
use windows::{
    Win32::{
        System::Com::*,
        UI::Shell::{IShellLinkW, ShellLink},
    },
    core::{HSTRING, Interface},
};

#[cfg(target_os = "windows")]
pub const ASSET: &str = "BUA-Dive-Setup.exe";
#[cfg(target_os = "linux")]
pub const ASSET: &str = "buadive_amd64.deb";
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub const ASSET: &str = "BUA-Dive-Setup.exe";

#[cfg(target_os = "windows")]
pub fn installed_path() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("Missing LocalAppData")?)
            .join("Programs")
            .join("BUA Dive")
            .join("buadive.exe"),
    )
}

#[cfg(target_os = "linux")]
pub fn installed_path() -> Result<PathBuf> {
    // .deb installs to /usr/bin/buadive; dev builds run from target/release/buadive
    if let Ok(exe) = std::env::current_exe() {
        if exe.starts_with("/usr/bin") || exe.starts_with("/usr/local/bin") {
            return Ok(exe);
        }
    }
    Ok(PathBuf::from("/usr/bin/buadive"))
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn installed_path() -> Result<PathBuf> {
    Ok(PathBuf::from("buadive"))
}

#[cfg(target_os = "windows")]
fn copy_app(source: &Path, target: &Path, shortcut: &Path) -> Result<()> {
    let folder = target.parent().context("Missing installation folder")?;
    fs::create_dir_all(folder).context("Could not create the installation directory")?;
    fs::create_dir_all(shortcut.parent().context("Missing Start menu")?).context("Could not create the Start menu directory")?;
    let temp = target.with_extension(format!("{}.tmp", std::process::id()));
    fs::copy(source, &temp).context("Could not copy the application into the installation directory")?;
    if let Err(err) = fs::rename(&temp, target) {
        let _ = fs::remove_file(&temp);
        return Err(err).context("Close BUA Dive and try setup again");
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().context("Could not initialize Windows shortcuts")?;
        let result = (|| -> Result<()> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(target))?;
            link.SetWorkingDirectory(&HSTRING::from(folder))?;
            link.cast::<IPersistFile>()?
                .Save(&HSTRING::from(shortcut), true)?;
            Ok(())
        })();
        CoUninitialize();
        result.context("Could not save the Start menu shortcut")
    }
}

#[cfg(target_os = "linux")]
fn copy_app(source: &Path, target: &Path, _shortcut: &Path) -> Result<()> {
    // Linux: .deb handles install; dev helper just copies binary.
    let folder = target.parent().context("Missing installation folder")?;
    fs::create_dir_all(folder).context("Could not create the installation directory")?;
    let temp = target.with_extension(format!("{}.tmp", std::process::id()));
    fs::copy(source, &temp).context("Could not copy the application")?;
    if let Err(err) = fs::rename(&temp, target) {
        let _ = fs::remove_file(&temp);
        return Err(err).context("Could not replace target (try sudo?)");
    }
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn copy_app(source: &Path, target: &Path, _shortcut: &Path) -> Result<()> {
    let folder = target.parent().context("Missing installation folder")?;
    fs::create_dir_all(folder)?;
    fs::copy(source, target)?;
    Ok(())
}

/// Explorer may give setup a private console that has already been detached.
/// Do not duplicate invalid console handles into the installed GUI process.
#[cfg(target_os = "windows")]
pub fn launch_app(target: &Path) -> Result<()> {
    Command::new(target)
        .current_dir(target.parent().context("Missing application directory")?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .spawn()
        .with_context(|| format!("Could not launch {}", target.display()))?;
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn launch_app(target: &Path) -> Result<()> {
    Command::new(target)
        .current_dir(target.parent().context("Missing application directory")?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("Could not launch {}", target.display()))?;
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn launch_app(target: &Path) -> Result<()> {
    Command::new(target).spawn().with_context(|| format!("Could not launch {}", target.display()))?;
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn setup(source: &Path, launch: bool) -> Result<()> {
    let target = installed_path()?;
    let shortcut = PathBuf::from(std::env::var_os("APPDATA").context("Missing AppData")?)
        .join(r"Microsoft\Windows\Start Menu\Programs\BUA Dive.lnk");
    copy_app(source, &target, &shortcut)?;
    if launch {
        launch_app(&target)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn setup(_source: &Path, _launch: bool) -> Result<()> {
    anyhow::bail!(
        "On Linux, install the .deb: sudo dpkg -i buadive_*_amd64.deb && sudo apt-get install -f"
    )
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn setup(_source: &Path, _launch: bool) -> Result<()> {
    anyhow::bail!("Unsupported platform for setup")
}

#[cfg(target_os = "windows")]
pub fn is_setup(path: &Path) -> bool {
    path.file_name().and_then(|f| f.to_str()).is_some_and(|s| {
        s.eq_ignore_ascii_case(ASSET) || s.to_ascii_lowercase().starts_with("bua-dive-setup (")
    })
}

#[cfg(target_os = "linux")]
pub fn is_setup(path: &Path) -> bool {
    // On Linux the binary is `buadive`; a stale Setup.exe in Downloads should not trigger setup.
    path.file_name().and_then(|f| f.to_str()).is_some_and(|s| {
        let low = s.to_ascii_lowercase();
        low.ends_with(".deb") && low.contains("buadive")
    })
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn is_setup(_path: &Path) -> bool {
    false
}

#[cfg(target_os = "windows")]
pub fn report_error(error: &anyhow::Error) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(format!("{error:#}")),
            windows::core::w!("BUA Dive setup"),
            MB_ICONERROR,
        );
    }
}

#[cfg(target_os = "linux")]
pub fn report_error(error: &anyhow::Error) {
    eprintln!("BUA Dive setup error: {error:#}");
    // Also try notify-send if available, but never fail on it.
    let _ = Command::new("notify-send")
        .args(["BUA Dive", &format!("{error:#}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn report_error(error: &anyhow::Error) {
    eprintln!("BUA Dive setup error: {error:#}");
}

#[cfg(target_os = "windows")]
#[test]
fn install_and_replace_in_isolated_profile() -> Result<()> {
    let folder = std::env::temp_dir().join(format!("bua-package-{}", std::process::id()));
    fs::create_dir(&folder)?;
    let source = folder.join(ASSET);
    let target = folder.join("app").join("buadive.exe");
    let link = folder.join("Start Menu").join("BUA Dive.lnk");
    for data in [b"old", b"new"] {
        fs::write(&source, data)?;
        copy_app(&source, &target, &link)?;
        assert_eq!(fs::read(&target)?, data);
        assert!(link.metadata()?.len() > 0);
    }
    fs::remove_dir_all(folder)?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn install_and_replace_in_isolated_profile() -> Result<()> {
    let folder = std::env::temp_dir().join(format!("bua-package-{}", std::process::id()));
    fs::create_dir(&folder)?;
    let source = folder.join("buadive");
    let target = folder.join("app").join("buadive");
    let link = folder.join("shortcut-stub");
    fs::write(&link, b"")?;
    for data in [b"old", b"new"] {
        fs::write(&source, data)?;
        copy_app(&source, &target, &link)?;
        assert_eq!(fs::read(&target)?, data);
    }
    fs::remove_dir_all(folder)?;
    Ok(())
}
