fn main() {
    println!("cargo:rerun-if-changed=assets/DriveCatalog.ico");
    if std::path::Path::new("assets/DriveCatalog.ico").is_file() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/DriveCatalog.ico");
        res.set("FileDescription", "Drive Catalog");
        res.set("ProductName", "Drive Catalog");
        res.compile().expect("compiling the Windows icon resource");
    } else {
        println!("cargo:warning=icon missing; run `cargo run --example make_icon`");
    }
}
