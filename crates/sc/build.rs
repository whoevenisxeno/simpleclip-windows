fn main() {
    // Off Windows there is nothing to embed.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/simpleclip.ico");
        res.set("ProductName", "SimpleClip");
        res.set("FileDescription", "SimpleClip command-line client");
        res.set("LegalCopyright", "MIT OR Apache-2.0");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed Windows resources: {e}");
        }
    }
}
