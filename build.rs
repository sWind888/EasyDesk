fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/easydesk.ico");
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:app.manifest");

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/easydesk.ico");
    if let Err(e) = res.compile() {
        println!("cargo:warning=Failed to compile Windows icon resource: {e}");
    }
}
