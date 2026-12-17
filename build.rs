#[cfg(windows)]
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "TermGate");
        res.set("FileDescription", "TermGate - Standalone SSH workspace");
        res.set("ProductVersion", env!("CARGO_PKG_VERSION"));
        if let Err(error) = res.compile() {
            eprintln!("cargo:warning=failed to embed Windows resources: {error}");
        }
    }
}

#[cfg(not(windows))]
fn main() {}
