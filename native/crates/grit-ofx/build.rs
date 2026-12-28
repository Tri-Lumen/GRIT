fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // grit-core runs on rayon, whose worker threads outlive any one call. A host
    // that dlclose()s the plug-in would unmap the code they are parked in.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-z,nodelete");
    }
}
