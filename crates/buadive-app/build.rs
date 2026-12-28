use std::path::PathBuf;

fn main() {
    let source = "../../assets/logo.png";
    println!("cargo:rerun-if-changed={source}");
    // Only embed Windows resources when targeting Windows — keep Linux .deb lean and portable.
    let _target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let logo = image::open(source).unwrap().thumbnail(256, 256).into_rgba8();
    std::fs::write(out.join("logo.rgba"), logo.as_raw()).unwrap();
    #[cfg(windows)]
    if _target_os == "windows" {
        let ico = out.join("buadive.ico");
        logo.save(&ico).unwrap();
        winresource::WindowsResource::new()
            .set_icon(ico.to_str().unwrap())
            .set("ProductName", "BUA Dive")
            .set("FileDescription", "BUA Dive")
            .compile()
            .unwrap();
    }
}
