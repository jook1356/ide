//! Generates the Material Icon Theme tables (`assets/material-icons/`, see its README) used by
//! `src/icons.rs`: every icon's SVG bytes and the sorted name → icon maps of its manifest.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

fn main() {
    let dir = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets/material-icons");
    println!("cargo:rerun-if-changed={}", dir.display());
    println!("cargo:rerun-if-changed={}", dir.join("material-icons.json").display());

    let json = std::fs::read_to_string(dir.join("material-icons.json")).expect("material-icons.json");
    let manifest: serde_json::Value = serde_json::from_str(&json).expect("material-icons.json parses");

    // Icon id -> index into ICONS (sorted by id). Only icons whose SVG file exists.
    let defs = manifest["iconDefinitions"].as_object().expect("iconDefinitions");
    let mut icons: BTreeMap<&str, std::path::PathBuf> = BTreeMap::new();
    for (id, def) in defs {
        let Some(rel) = def["iconPath"].as_str() else { continue };
        let file = rel.rsplit('/').next().unwrap_or(rel);
        let path = dir.join("icons").join(file);
        if path.is_file() {
            icons.insert(id, path);
        }
    }
    let index: BTreeMap<&str, usize> = icons.keys().enumerate().map(|(i, id)| (*id, i)).collect();

    let mut out = String::new();
    writeln!(out, "pub const ICON_COUNT: usize = {};", icons.len()).unwrap();
    writeln!(out, "pub static ICONS: [&[u8]; ICON_COUNT] = [").unwrap();
    for path in icons.values() {
        writeln!(out, "    include_bytes!({:?}),", path.to_string_lossy()).unwrap();
    }
    writeln!(out, "];").unwrap();

    for (key, name) in [
        ("file", "FILE"),
        ("folder", "FOLDER"),
        ("folderExpanded", "FOLDER_OPEN"),
    ] {
        let id = manifest[key].as_str().expect("default icon id");
        writeln!(out, "pub const {name}: u16 = {};", index[id]).unwrap();
    }

    // name -> icon maps, keys lowercased and sorted for binary search.
    for (key, name) in [
        ("fileNames", "FILE_NAMES"),
        ("fileExtensions", "FILE_EXTENSIONS"),
        ("folderNames", "FOLDER_NAMES"),
        ("folderNamesExpanded", "FOLDER_NAMES_OPEN"),
    ] {
        let map: BTreeMap<String, usize> = manifest[key]
            .as_object()
            .expect("name map")
            .iter()
            .filter_map(|(k, v)| Some((k.to_lowercase(), *index.get(v.as_str()?)?)))
            .collect();
        writeln!(out, "pub static {name}: [(&str, u16); {}] = [", map.len()).unwrap();
        for (k, i) in &map {
            writeln!(out, "    ({k:?}, {i}),").unwrap();
        }
        writeln!(out, "];").unwrap();
    }

    let dest = Path::new(&std::env::var("OUT_DIR").unwrap()).join("material_icons.rs");
    std::fs::write(dest, out).unwrap();
}
