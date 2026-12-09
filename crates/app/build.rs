//! oboe (audio Android, via cpal) is C++ code: link the NDK's static C++
//! runtime into liblistening_unicorns.so, otherwise Android refuses to load it.
//! On Windows, embed the app icon in the executable.
fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("android") => {
            println!("cargo:rustc-link-arg=-lc++_static");
            println!("cargo:rustc-link-arg=-lc++abi");
        }
        Ok("windows") => {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("../../assets/icon.ico");
            if let Err(e) = res.compile() {
                // A missing resource compiler must not break the build.
                println!("cargo:warning=could not embed the app icon: {e}");
            }
        }
        _ => {}
    }
}
