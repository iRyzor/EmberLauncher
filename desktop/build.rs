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
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("art.rs");
    fs::write(out, table).unwrap();
}
