use std::path::Path;
fn check(path: &Path) -> usize {
    let mut count = 0;
    for entry in path.read_dir().unwrap() {
        let f = entry.unwrap().path();
        if f.is_dir() {
            count += check(&f)
        } else if f.file_name().unwrap() == "registry.yaml" {
            let root = f.parent().unwrap();
            let program = codel_compiler::compile(
                &["registry.yaml"],
                &std::fs::read_to_string(root.join("input-schema.yaml")).unwrap(),
                |path| codel_compiler::read(root, path),
            )
            .unwrap_or_else(|e| panic!("{f:?} {e}"));
            assert!(program.warnings.is_empty(), "{f:?}: {:?}", program.warnings);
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
                .join("../../examples/policies")
                .as_path()
        ),
        5
    )
}
