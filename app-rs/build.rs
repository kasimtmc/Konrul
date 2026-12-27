//! Windows' resources (KompozR's helper): Konrul's icon (Explorer's, the menus' konrul.exe,0, the taskbar's), its
//! manifest (Windows 10 and 11, per-monitor DPI, UTF-8) and its version information. Nothing for the other targets.
//!
//! GCC's targets (Linux, and Windows with MinGW): openh264's C++ asks for `-lstdc++`, which rustc links dynamically
//! (it puts -Bdynamic before it, so `-static` doesn't reach it): on Windows the program would need libstdc++-6.dll,
//! libgcc_s_seh-1.dll and libwinpthread-1.dll beside it, on Linux a libstdc++ at least as new as the build's. A
//! folder searched first holding only GCC's static libstdc++.a makes ld take that one (on Windows its pthread and
//! unwinding come from the static libpthread.a and libgcc_eh rustc already adds), as the C++ build's `-static` and
//! `-static-libstdc++` did.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    kompoz_platform::build::windows_resources(&kompoz_platform::build::WindowsResources {
        name: "Konrul",
        icon: &["konrul.ico"],
    });
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if env == "gnu" && (os == "windows" || os == "linux") {
        static_libstdcxx(os == "windows");
    }
}

/// The C++ compiler cc uses for the target (its environment variables, in its order), asked where its libstdc++.a is.
fn static_libstdcxx(mingw: bool) {
    let target = std::env::var("TARGET").unwrap_or_default();
    let cross = target != std::env::var("HOST").unwrap_or_default();
    let mut names = vec![format!("CXX_{target}"), format!("CXX_{}", target.replace('-', "_"))];
    names.push(if cross { "TARGET_CXX" } else { "HOST_CXX" }.into());
    names.push("CXX".into());
    for name in &names {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let compiler = names
        .iter()
        // (a cross build doesn't take the host's CXX)
        .filter(|name| !(cross && name.as_str() == "CXX"))
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_else(|| if mingw { "x86_64-w64-mingw32-g++" } else { "c++" }.into());
    let output = Command::new(&compiler)
        .arg("-print-file-name=libstdc++.a")
        .output()
        .unwrap_or_else(|error| panic!("{compiler}: {error}"));
    let library = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    // Without a full path the compiler only echoes the name back: no static libstdc++ to take.
    assert!(library.is_absolute() && library.is_file(), "{compiler} has no static libstdc++.a ({library:?})");
    let folder = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("static-libstdcxx");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(&library, folder.join("libstdc++.a")).unwrap();
    println!("cargo:rustc-link-search=native={}", folder.display());
}
