fn main() {
    const ICON: &str = "assets/manage-terminal.ico";
    println!("cargo:rerun-if-changed={ICON}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon(ICON)
            .compile()
            .expect("could not embed the Windows application icon");
    }
}
