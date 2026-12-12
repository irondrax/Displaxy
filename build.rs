fn main() {
    // Manifest (DPI-Bewusstsein, Common Controls v6) und Versionsinfo einbetten – nur für Windows-Ziele.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("res/app.rc", embed_resource::NONE)
            .manifest_required()
            .unwrap();
    }
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/app.manifest");
    println!("cargo:rerun-if-changed=res/displaxy.ico");
}
