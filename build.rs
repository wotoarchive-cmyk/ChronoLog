//! Embeds the icons and the program name in `chronolog.exe`.

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=assets/chronolog.ico");
    println!("cargo:rerun-if-changed=assets/chronolog-paused.ico");
    // Explorer shows the icon with the lowest number; `src/tray.rs` loads both by number.
    winresource::WindowsResource::new()
        .set_icon_with_id("assets/chronolog.ico", "1")
        .set_icon_with_id("assets/chronolog-paused.ico", "2")
        .set("ProductName", "ChronoLog")
        // The name shown in Task Manager and its Startup apps page.
        .set("FileDescription", "ChronoLog")
        .set("LegalCopyright", "wotoarchive-cmyk, GPL-3.0-or-later")
        .compile()
}
