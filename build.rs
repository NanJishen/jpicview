fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=assets/logo.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/logo.ico");
        res.set("ProductName", "极限看图");
        res.set("FileDescription", "极限看图");
        if let Err(e) = res.compile() {
            eprintln!("cargo:warning=Failed to embed Windows icon resource: {e}");
        }
    }
}
