//! Embeds the icon in the Windows executable. Does nothing elsewhere.

fn main() {
    println!("cargo:rerun-if-changed=../../packaging/icons/grit.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../packaging/icons/grit.ico");
        if let Err(e) = res.compile() {
            println!("cargo:warning=no icon in the executable: {e}");
        }
    }
}
