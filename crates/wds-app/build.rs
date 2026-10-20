fn main() {
    // The executable's icon in Explorer, the taskbar and shortcuts.
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("../../packaging/icons/waterdatastudio.ico")
        .compile()
        .expect("Windows resources compile");
}
