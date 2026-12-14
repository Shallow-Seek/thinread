//! Embeds realtime-tex's TeX and Lua support files (third_party/realtime-tex/tex)
//! so the live preview works from the installed and portable executables, with
//! no repository files at run time. Its tests and experiments stay out.
use std::{fmt::Write as _, path::Path};

fn collect(root: &Path, directory: &Path, files: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut entries = entries.flatten().collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let relative = path
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if path.is_dir() {
            if !matches!(relative.as_str(), "tests" | "experiments") {
                collect(root, &path, files);
            }
        } else {
            files.push(relative);
        }
    }
}

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let root = Path::new(&manifest).join("third_party/realtime-tex/tex");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    collect(&root, &root, &mut files);
    assert!(
        files.iter().any(|file| file == "rtex-dl.lua"),
        "realtime-tex support files are missing: run `git submodule update --init`"
    );
    let mut source = String::from("pub(crate) const RTEX_TEX_FILES: &[(&str, &[u8])] = &[\n");
    for file in &files {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
        writeln!(
            source,
            "    ({file:?}, include_bytes!({:?})),",
            root.join(file).display().to_string()
        )
        .unwrap();
    }
    source.push_str("];\n");
    let out = std::env::var("OUT_DIR").unwrap();
    std::fs::write(Path::new(&out).join("rtex_tex.rs"), source).unwrap();
}
