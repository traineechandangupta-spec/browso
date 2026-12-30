fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set("ProductName", "Browso")
            .set("FileDescription", "Browso Standalone Browser & Media Player")
            .set("ProductVersion", "1.0.0")
            .set("FileVersion", "1.0.0.0")
            .set("InternalName", "Browso.exe")
            .set("OriginalFilename", "Browso.exe");
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource skipped: {e}");
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
}
