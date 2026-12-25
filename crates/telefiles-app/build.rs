fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut res = winres::WindowsResource::new();
        res.set_icon("../../assets/icons/telefiles.ico");
        res.set("ProductName", "TeleFiles");
        res.set(
            "FileDescription",
            "TeleFiles — Telegram & Google Drive Desktop Client",
        );
        res.set("CompanyName", "RiFiT3");
        res.set(
            "LegalCopyright",
            "Copyright (c) 2026 RiFiT3 / TeleFiles Contributors (MIT)",
        );
        if let Err(e) = res.compile() {
            println!("cargo:warning=Could not embed Windows icon: {e}");
        }
    }
}
