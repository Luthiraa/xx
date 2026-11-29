use std::env;

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let info = concat!(env!("CARGO_MANIFEST_DIR"), "/build/Info.plist");
        println!("cargo:rerun-if-changed=build/Info.plist");
        println!("cargo:rustc-link-arg=-mmacosx-version-min=14.0");
        println!("cargo:rustc-link-arg=-Wl,-sectcreate,__TEXT,__info_plist,{info}");
    }
}
