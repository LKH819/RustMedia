//! Puts the icon and the version into the program, where Explorer and Windows' list of default apps look for them.

use std::env::var;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/rustmedia.ico");
    if var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let (version, root) = (var("CARGO_PKG_VERSION").unwrap(), var("CARGO_MANIFEST_DIR").unwrap());
    let part = |name: &str| var(name).unwrap();
    let numbers = [part("CARGO_PKG_VERSION_MAJOR"), part("CARGO_PKG_VERSION_MINOR"), part("CARGO_PKG_VERSION_PATCH"), "0".into()].join(",");
    let icon = format!("{root}/assets/rustmedia.ico").replace('\\', "/");
    // 0409 is English, and 04B0 (1200) is UTF-16. FileDescription is the name that "Open with" shows.
    let script = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 1
{{
  BLOCK "StringFileInfo" {{
    BLOCK "040904B0" {{
      VALUE "FileDescription", "RustMedia"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "rustmedia"
      VALUE "OriginalFilename", "rustmedia.exe"
      VALUE "ProductName", "RustMedia"
      VALUE "ProductVersion", "{version}"
    }}
  }}
  BLOCK "VarFileInfo" {{ VALUE "Translation", 0x409, 1200 }}
}}
"#
    );
    let path = format!("{}/rustmedia.rc", var("OUT_DIR").unwrap());
    std::fs::write(&path, script).unwrap();
    embed_resource::compile(&path, embed_resource::NONE).manifest_optional().unwrap();
}
