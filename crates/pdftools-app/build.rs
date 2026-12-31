use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src/macos_open_events.m");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if cfg!(target_os = "macos") && target_os == "macos" {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
        let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
        let apple_arch = match target_arch.as_str() {
            "aarch64" => "arm64",
            "x86_64" => "x86_64",
            other => panic!("Unsupported macOS target architecture: {other}"),
        };

        let obj_path = out_dir.join("macos_open_events.o");
        let lib_path = out_dir.join("libmacos_open_events.a");

        let status = Command::new("xcrun")
            .args([
                "clang",
                "-c",
                "-O2",
                "-fobjc-arc",
                "-arch",
                apple_arch,
                "-mmacosx-version-min=12.0",
                "src/macos_open_events.m",
                "-o",
            ])
            .arg(&obj_path)
            .status()
            .expect("failed to invoke xcrun clang for macos_open_events.m");
        assert!(
            status.success(),
            "xcrun clang failed compiling src/macos_open_events.m (status: {status})"
        );

        let ar_status = Command::new("ar")
            .arg("rcs")
            .arg(&lib_path)
            .arg(&obj_path)
            .status()
            .expect("failed to invoke ar for libmacos_open_events.a");
        assert!(
            ar_status.success(),
            "ar failed building libmacos_open_events.a (status: {ar_status})"
        );

        println!("cargo:rustc-link-search=native={}", out_dir.display());
        println!("cargo:rustc-link-lib=static=macos_open_events");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=AppKit");
    }
}
