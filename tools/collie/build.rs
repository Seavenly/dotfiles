use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    let target = env::var("CARGO_CFG_TARGET_OS");
    println!("cargo:rerun-if-changed=build.rs");
    if target.as_deref() == Ok("android") {
        const MANIFEST: &str = "android/AndroidManifest.xml";
        println!("cargo:rerun-if-changed={MANIFEST}");
        let manifest = fs::read_to_string(MANIFEST).expect("Read the Android manifest");
        let version = manifest
            .split_once("android:versionName=\"")
            .and_then(|(_, tail)| tail.split_once('"'))
            .map(|(version, _)| version)
            .filter(|version| !version.is_empty() && !version.contains(char::is_whitespace))
            .expect("Android manifest must declare a literal versionName");
        println!("cargo:rustc-env=COLLIE_ANDROID_VERSION={version}");
    }
    println!("cargo:rustc-check-cfg=cfg(collie_webview)");
    if target.as_deref() == Ok("macos")
        || (target.as_deref() == Ok("android")
            && env::var_os("CARGO_FEATURE_ANDROID_CLIENT").is_some())
    {
        println!("cargo:rustc-cfg=collie_webview");
    }
    if target.as_deref() != Ok("macos") {
        return;
    }
    println!("cargo:rerun-if-changed=native/report_paths.h");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        _ => panic!("Unsupported macOS architecture"),
    };
    let mut objects = Vec::new();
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
        objects.push(object);
    }
    let archive = out.join("libcollie_native.a");
    let status = Command::new("xcrun")
        .args(["libtool", "-static", "-o"])
        .arg(&archive)
        .args(objects)
        .status()
        .expect("Run macOS libtool");
    assert!(
        status.success(),
        "Archive Collie's native platform adapters"
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=collie_native");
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
