fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=../../assets/galer-icon.ico");
        let icon_path = std::path::Path::new("../../assets/galer-icon.ico");
        if icon_path.exists() {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("../../assets/galer-icon.ico");
            res.set("ProductName", "GALER");
            res.set(
                "FileDescription",
                "GALER - Global Agentic Liquidity & Execution Router",
            );
            res.set("OriginalFilename", "galer-desktop.exe");
            if let Err(err) = res.compile() {
                println!("cargo:warning=failed to embed Windows icon resource: {err}");
            }
        }
    }
}
