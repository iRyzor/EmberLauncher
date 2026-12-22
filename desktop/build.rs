// Embeds the key art named by games/catalog.json, so a new game needs no UI code.
use std::{env, fs, path::PathBuf};

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("..");
    let catalog = root.join("games/catalog.json");
    println!("cargo:rerun-if-changed={}", catalog.display());
    let parsed: serde_json::Value =
        serde_json::from_slice(&fs::read(&catalog).unwrap()).expect("invalid game catalog");
    let mut table = String::from("pub static ART: &[(&str, &[u8])] = &[\n");
    for game in parsed["games"].as_array().unwrap() {
        let Some(art) = game["brand"]["artwork"].as_str() else {
            continue;
        };
        let file = root.join("public").join(art.trim_start_matches('/'));
        println!("cargo:rerun-if-changed={}", file.display());
        table.push_str(&format!("    ({art:?}, include_bytes!({file:?})),\n"));
    }
    table.push_str("];\n");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out.join("art.rs"), table).unwrap();

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resource(&out);
    }
}

/// Icon (resource 1, which the window also loads) and version information.
/// The application manifest comes from the UI toolkit.
fn windows_resource(out: &std::path::Path) {
    let icon = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("packaging/icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let numbers = ["MAJOR", "MINOR", "PATCH"]
        .map(|part| env::var(format!("CARGO_PKG_VERSION_{part}")).unwrap())
        .join(",");
    let icon = icon.to_str().unwrap().replace('\\', "/");
    let script = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "ember"
      VALUE "FileDescription", "Ember Launcher"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "ember-launcher"
      VALUE "OriginalFilename", "ember-launcher.exe"
      VALUE "ProductName", "Ember Launcher"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let file = out.join("ember.rc");
    fs::write(&file, script).unwrap();
    embed_resource::compile(&file, embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
