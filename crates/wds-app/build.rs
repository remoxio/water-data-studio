fn main() {
    // The executable's icon in Explorer, the taskbar and shortcuts.
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("../../packaging/icons/waterdatastudio.ico")
        .compile()
        .expect("Windows resources compile");

    // macOS names an app outside a bundle after its executable, in the menu
    // bar, the Dock and the app switcher, unless the binary carries an
    // Info.plist with its name.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=Info.plist");
        let plist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Info.plist");
        println!(
            "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}",
            plist.display()
        );
    }
}
