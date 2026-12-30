fn main() {
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../assets/simpleclip.ico");
    res.set("ProductName", "SimpleClip");
    res.set("FileDescription", "SimpleClip command-line client");
    res.set("LegalCopyright", "MIT");
    if let Err(e) = res.compile() {
        println!("cargo:warning=could not embed Windows resources: {e}");
    }
}
