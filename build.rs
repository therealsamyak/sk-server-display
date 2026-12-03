//! Windows app icon: embeds `assets/icon/server-status-display.ico` as icon
//! resource 1, which GPUI loads for the window and taskbar icon.
//!
//! macOS camera usage text: embeds `assets/macos/Info.plist` in the
//! executable's `__TEXT,__info_plist` section. macOS reads the camera usage
//! description from it when the bare executable asks for camera access.

const ICON_RESOURCE_SCRIPT: &str = "assets/icon/server-status-display.rc";
const ICON_FILE: &str = "assets/icon/server-status-display.ico";
const MACOS_INFO_PLIST: &str = "assets/macos/Info.plist";

fn main() {
    println!("cargo:rerun-if-changed={ICON_RESOURCE_SCRIPT}");
    println!("cargo:rerun-if-changed={ICON_FILE}");
    println!("cargo:rerun-if-changed={MACOS_INFO_PLIST}");

    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("windows") => {
            embed_resource::compile(ICON_RESOURCE_SCRIPT, embed_resource::NONE)
                .manifest_optional()
                .expect("compile the Windows app icon resource");
        }
        Ok("macos") => {
            let manifest =
                std::env::var("CARGO_MANIFEST_DIR").expect("Cargo sets the manifest dir");
            let plist = std::path::Path::new(&manifest).join(MACOS_INFO_PLIST);
            println!(
                "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}",
                plist.display()
            );
        }
        _ => {}
    }
}
