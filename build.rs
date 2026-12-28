// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

fn main() {
    println!("cargo:rerun-if-changed=cpp/capture_bridge.cpp");
    println!("cargo:rerun-if-env-changed=HAIKU_SYSROOT");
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
            .include(format!("{sysroot}/boot/system/develop/headers"))
            .include(format!("{sysroot}/boot/system/develop/headers/os"))
            .include(format!("{sysroot}/boot/system/develop/headers/os/app"))
            .include(format!("{sysroot}/boot/system/develop/headers/os/interface"))
            .include(format!("{sysroot}/boot/system/develop/headers/os/storage"))
            .include(format!("{sysroot}/boot/system/develop/headers/os/support"))
            .compile("renku_capture_bridge");
        println!("cargo:rustc-link-lib=be");
        println!("cargo:rustc-link-lib=stdc++");
    }
}
