fn main() {
    println!("cargo:rerun-if-changed=assets/logo/logo.ico");
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/logo/logo.ico");
        res.set("ProductName", "Laptop Setup");
        res.set("FileDescription", "Laptop Setup (Windows x64)");
        if let Err(err) = res.compile() {
            println!("cargo:warning=failed to embed Windows resources: {err}");
        }
    }
}
