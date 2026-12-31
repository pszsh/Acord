let metadata = r#"{"target_directory": "/w/target", "packages": [
    {"name": "outer", "targets": [{"name": "outer", "kind": ["lib"], "src_path": "/w/src/lib.a"}, {"name": "tool-one", "kind": ["bin"], "src_path": "/w/src/main.a"}]},
    {"name": "inner", "targets": [{"name": "in-ner", "kind": ["bin"], "src_path": "/w/src/inner/main.a"}, {"name": "build", "kind": ["custom-build"], "src_path": "/w/src/inner/deep/build.rs"}]}
]}"#
let target = |flags: &[&str], at: &str| Some(Target { flags: flags.iter().map(|flag| flag.to_string()).collect(), documented_as: at.to_string() })

seed target_of as holds {
    make holds(metadata, "/w/src/a/b.a") when target(&["-p", "outer", "--lib"], "/w/target/doc/outer.json")
    break holds(metadata, "/w/src/inner/b.a") when target(&["-p", "outer", "--lib"], "/w/target/doc/outer.json")

    make holds(metadata, "/w/src/inner/deep/b.a") when target(&["-p", "inner", "--bin", "in-ner"], "/w/target/doc/in_ner.json")
    break holds(&metadata.replace("custom-build", "bin"), "/w/src/inner/deep/b.a") when target(&["-p", "inner", "--bin", "in-ner"], "/w/target/doc/in_ner.json")

    make holds(metadata, "/w/tests/b.a") when None
    break holds(metadata, "/w/src/b.a") when None
}
