//! Compiles linuxkpi's runtime and one Linux driver into this daemon.
//!
//! LKPI_ROOT: the linuxkpi recipe directory (include/, runtime/, drivers/)
//! LKPI_DRIVER: the driver's name (drivers/<name>/, KBUILD_MODNAME)
//! LKPI_DRIVER_SRC: the driver's Linux sources (*.c built; headers from
//! include/ in the Linux tree under linux/)

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let root = PathBuf::from(env::var("LKPI_ROOT").expect("LKPI_ROOT"));
    let driver = env::var("LKPI_DRIVER").expect("LKPI_DRIVER");
    let src = PathBuf::from(env::var("LKPI_DRIVER_SRC").expect("LKPI_DRIVER_SRC"));
    for var in ["LKPI_ROOT", "LKPI_DRIVER", "LKPI_DRIVER_SRC"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    println!("cargo:rustc-env=LKPI_DRIVER={driver}");

    let mut build = cc::Build::new();
    // The driver sees only linuxkpi's headers and the compiler's own
    // freestanding ones (stddef.h, stdint.h, stdarg.h, stdbool.h)
    let compiler = build.get_compiler();
    let out = Command::new(compiler.path())
        .arg("-print-file-name=include")
        .output()
        .expect("failed to ask the C compiler for its include directory");
    let builtin = String::from_utf8(out.stdout).unwrap().trim().to_string();

    build
        .flag("-std=gnu11")
        .flag("-ffreestanding")
        .flag("-nostdinc")
        .flag(format!("-isystem{builtin}"))
        .flag("-fno-strict-aliasing")
        .flag("-fno-common")
        .include(root.join("include"))
        .include(&src)
        .define("KBUILD_MODNAME", format!("\"{driver}\"").as_str())
        .define("__KERNEL__", None)
        // Linux code is built as it is: its warnings are not ours to fix
        .warnings(false)
        .flag_if_supported("-w");

    let mut files = vec![root.join("runtime/lkpi.c")];
    // What the driver needs from Linux files not built, if anything
    let glue = root.join("drivers").join(&driver).join("glue.c");
    if glue.exists() {
        files.push(glue);
    }
    let mut linux: Vec<PathBuf> = std::fs::read_dir(&src)
        .expect("LKPI_DRIVER_SRC")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "c"))
        .collect();
    linux.sort();
    files.extend(linux);
    for f in &files {
        println!("cargo:rerun-if-changed={}", f.display());
        build.file(f);
    }
    println!("cargo:rerun-if-changed={}", root.join("include").display());
    build.compile("lkpi_driver");
}
