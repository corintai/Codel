use std::path::Path;
fn check(path: &Path) -> usize {
    let mut count = 0;
    for entry in path.read_dir().unwrap() {
        let f = entry.unwrap().path();
        if f.is_dir() {
            count += check(&f)
        } else if f.file_name().unwrap() == "registry.yaml" {
            let folder = f.parent().unwrap();
            let root = if folder.ends_with("online") {
                folder.parent().unwrap()
            } else {
                folder
            };
            let name = f
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            codel_compiler::compile(
                &[&name],
                &std::fs::read_to_string(folder.join("input-schema.yaml")).unwrap(),
                |path| codel_compiler::read(root, path),
            )
            .unwrap_or_else(|e| panic!("{f:?} {e}"));
            count += 1;
        }
    }
    count
}
#[test]
fn all_examples_compile() {
    assert_eq!(
        check(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples")
                .as_path()
        ),
        34
    )
}
