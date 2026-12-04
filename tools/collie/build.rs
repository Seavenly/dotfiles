use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    println!("cargo:rerun-if-changed=native/report_paths.h");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        _ => panic!("Unsupported macOS architecture"),
    };
    for bridge in ["local_html", "microphone", "notifications"] {
        let source = format!("native/{bridge}.m");
        println!("cargo:rerun-if-changed={source}");
        let object = out.join(format!("{bridge}.o"));
        let status = Command::new("xcrun")
            .args([
                "clang",
                "-arch",
                arch,
                "-fobjc-arc",
                "-fmodules",
                "-c",
                &source,
                "-o",
            ])
            .arg(&object)
            .status()
            .expect("Run the macOS clang compiler");
        assert!(status.success(), "Compile the {bridge} bridge");
        println!("cargo:rustc-link-arg-bin=collie={}", object.display());
    }
    for framework in [
        "AppKit",
        "AVFoundation",
        "WebKit",
        "UniformTypeIdentifiers",
        "UserNotifications",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}
