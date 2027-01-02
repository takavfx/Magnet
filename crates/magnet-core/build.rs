use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/jobs/macos_thumbnail.m");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let object = out.join("macos_thumbnail.o");
    let archive = out.join("libmagnet_thumbnail.a");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        other => panic!("Unsupported macOS architecture: {other}"),
    };
    let status = Command::new("xcrun")
        .args(["clang", "-arch", arch, "-fobjc-arc", "-Wno-deprecated-declarations", "-c", "src/jobs/macos_thumbnail.m", "-o"])
        .arg(&object).status().expect("Run xcrun clang for macOS thumbnails");
    assert!(status.success(), "Could not compile macOS thumbnail backend");
    let status = Command::new("ar").arg("crs").arg(&archive).arg(&object)
        .status().expect("Run ar for macOS thumbnails");
    assert!(status.success(), "Could not archive macOS thumbnail backend");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=magnet_thumbnail");
    for framework in ["Foundation", "AVFoundation", "CoreMedia", "CoreGraphics", "ImageIO"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
