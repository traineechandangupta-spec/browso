use std::path::PathBuf;

fn main() {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_else(|_| ".".into()));
    let embedded_out = out_dir.join("embedded_browso.bin");

    // When build.ps1 builds browso-app before browso-setup, embed target/release/browso.exe
    // directly into Browso-Setup.exe for a true single-file installer.
    let release_exe = PathBuf::from("../../target/release/browso.exe");
    println!("cargo:rerun-if-changed=../../target/release/browso.exe");
    if release_exe.exists() {
        if let Ok(bytes) = std::fs::read(&release_exe) {
            if !bytes.is_empty() {
                let _ = std::fs::write(&embedded_out, &bytes);
                println!("cargo:rustc-cfg=has_embedded_browso");
            }
        }
    }
    if !embedded_out.exists() {
        let _ = std::fs::write(&embedded_out, b"");
    }

    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set("ProductName", "Browso Setup")
            .set("FileDescription", "Browso Animated Per-User Installer")
            .set("ProductVersion", "1.0.0")
            .set("FileVersion", "1.0.0.0");

        let icon = PathBuf::from("../../assets/browso.ico");
        if icon.exists() {
            res.set_icon("../../assets/browso.ico");
        }

        res.set_manifest(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="1.0.0.0" processorArchitecture="*" name="Browso.Setup" type="win32"/>
  <description>Browso Per-User Installer</description>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>"#,
        );

        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource skipped: {e}");
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/browso.ico");
}
