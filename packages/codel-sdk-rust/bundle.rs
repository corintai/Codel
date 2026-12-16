// Shared by the SDK and the unpublished CLI build scripts. Cargo dereferences
// the SDK's spec/ symlink when it creates the standalone source crate.
use std::{env, fs, path::Path};

pub fn embed(directory: &str) {
    let root = Path::new(directory).canonicalize().unwrap();
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    collect(&root, &root, &mut files);
    files.sort();
    let mut source = String::from("&[\n");
    for file in files {
        let path = root.join(&file);
        source.push_str(&format!("({file:?}, include_str!({path:?})),\n"));
    }
    source.push(']');
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("files.rs"),
        source,
    )
    .unwrap();
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            collect(root, &path, files);
        } else {
            assert!(kind.is_file(), "expected a regular file: {path:?}");
            files.push(
                path.strip_prefix(root)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .replace('\\', "/"),
            );
        }
    }
}
