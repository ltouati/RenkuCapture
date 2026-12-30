// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=cpp/capture_bridge.cpp");
    println!("cargo:rerun-if-changed=cpp/capture_tray.cpp");
    println!("cargo:rerun-if-changed=cpp/capture_tray_logic.h");
    println!("cargo:rerun-if-env-changed=HAIKU_SYSROOT");
    println!("cargo:rerun-if-env-changed=CXX_x86_64_unknown_haiku");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "haiku" {
        let sysroot = std::env::var("HAIKU_SYSROOT").unwrap_or_else(|_| {
            "/home/ltouati/projects/haiku/haiku-nvmm/generated.x86_64/cross-tools-x86_64/sysroot"
                .to_string()
        });
        let mut build = cc::Build::new();
        build
            .cpp(true)
            .file("cpp/capture_bridge.cpp")
            .flag("-std=c++17")
            .flag("-O2")
            .flag(format!("--sysroot={sysroot}"))
            .include("cpp")
            .include(format!("{sysroot}/boot/system/develop/headers"))
            .include(format!("{sysroot}/boot/system/develop/headers/os"))
            .include(format!("{sysroot}/boot/system/develop/headers/os/app"))
            .include(format!("{sysroot}/boot/system/develop/headers/os/interface"))
            .include(format!("{sysroot}/boot/system/develop/headers/os/storage"))
            .include(format!("{sysroot}/boot/system/develop/headers/os/support"))
            .compile("renku_capture_bridge");
        println!("cargo:rustc-link-lib=be");
        println!("cargo:rustc-link-lib=stdc++");

        // Build tiny standalone Deskbar replicant add-on (`CaptureTray`, ~20 KB)
        // placed next to `renku-capture` in `target/x86_64-unknown-haiku/<profile>/`.
        let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR missing"));
        let profile_dir = out_dir
            .ancestors()
            .find(|p| p.file_name().is_some_and(|n| n == "build"))
            .and_then(|p| p.parent())
            .expect("cannot derive Cargo profile output directory")
            .to_path_buf();
        let tray_out = profile_dir.join("CaptureTray");
        let cxx = std::env::var("CXX_x86_64_unknown_haiku").unwrap_or_else(|_| {
            "/home/ltouati/projects/haiku/haiku-nvmm/generated.x86_64/cross-tools-x86_64/bin/x86_64-unknown-haiku-g++"
                .to_string()
        });
        let status = Command::new(&cxx)
            .args([
                "-shared",
                "-fPIC",
                "-std=c++17",
                "-O2",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-Wno-multichar",
                &format!("--sysroot={sysroot}"),
                "-Icpp",
                &format!("-I{sysroot}/boot/system/develop/headers"),
                &format!("-I{sysroot}/boot/system/develop/headers/os"),
                &format!("-I{sysroot}/boot/system/develop/headers/os/app"),
                &format!("-I{sysroot}/boot/system/develop/headers/os/interface"),
                &format!("-I{sysroot}/boot/system/develop/headers/os/storage"),
                &format!("-I{sysroot}/boot/system/develop/headers/os/support"),
                "cpp/capture_tray.cpp",
                "-o",
                tray_out.to_str().expect("non-UTF8 tray output path"),
                &format!("-L{sysroot}/boot/system/develop/lib"),
                &format!("-L{sysroot}/boot/system/lib"),
                "-L/system/develop/lib",
                "-L/system/lib",
                "-Wl,-rpath-link,/system/lib",
                "-lbe",
                "-lroot",
                "-lstdc++",
            ])
            .status()
            .unwrap_or_else(|e| panic!("failed to invoke {cxx} for CaptureTray: {e}"));
        assert!(status.success(), "CaptureTray Deskbar add-on build failed");
    }
}
