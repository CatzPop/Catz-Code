fn main() {
    // Embeds assets/icon.ico as the exe icon (Explorer, shortcuts, pinned taskbar items).
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/app.rc");
    embed_resource::compile("assets/app.rc", embed_resource::NONE).manifest_optional().unwrap();
}
