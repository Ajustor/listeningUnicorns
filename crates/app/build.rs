//! oboe (audio Android, via cpal) is C++ code: link the NDK's static C++
//! runtime into libmusic_player.so, otherwise Android refuses to load it.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-arg=-lc++_static");
        println!("cargo:rustc-link-arg=-lc++abi");
    }
}
