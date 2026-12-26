//! Embeds the icon, version details and application manifest.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    let mut r = winresource::WindowsResource::new();
    r.set_icon_with_id("assets/icon.ico", "1")
        .set_manifest_file("assets/app.manifest")
        .set("ProductName", "Task Manager X")
        .set("FileDescription", "Task Manager X")
        .set("LegalCopyright", "MIT License");
    r.compile().expect("resources need the Windows SDK's rc.exe");
}
