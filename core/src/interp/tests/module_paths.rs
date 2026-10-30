use std::path::PathBuf;

use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

#[test]
fn add_top_level_path_lists() {
    let i = Interpreter::new();
    i.add_module_path("spice", "/opt/acord/modules/spice");
    i.add_module_path("ring", "/opt/acord/modules/ring");
    let paths = i.list_module_paths();
    assert_eq!(paths.len(), 2);
    assert_eq!(paths[0].0, "ring");
    assert_eq!(paths[1].0, "spice");
}

#[test]
fn add_top_redefines_last_wins() {
    let i = Interpreter::new();
    i.add_module_path("spice", "/first");
    i.add_module_path("spice", "/second");
    let paths = i.list_module_paths();
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].1, PathBuf::from("/second"));
}

#[test]
fn resolve_top_only() {
    let i = Interpreter::new();
    i.add_module_path("work", "/home/x/work");
    let r = i.resolve_module_path(&["work"]);
    assert_eq!(r, Some(PathBuf::from("/home/x/work")));
}

#[test]
fn resolve_sub_falls_through_to_top() {
    let i = Interpreter::new();
    i.add_module_path("work", "/home/x/work");
    let r = i.resolve_module_path(&["work", "calc"]);
    assert_eq!(r, Some(PathBuf::from("/home/x/work/calc")));
}

#[test]
fn resolve_sub_override_takes_precedence() {
    let i = Interpreter::new();
    i.add_module_path("work", "/home/x/work");
    i.add_module_subpath("work", "calc", "/elsewhere/calculations");
    let r = i.resolve_module_path(&["work", "calc"]);
    assert_eq!(r, Some(PathBuf::from("/elsewhere/calculations")));
}

#[test]
fn resolve_deep_segments_extend_hierarchy_under_sub_override() {
    let i = Interpreter::new();
    i.add_module_path("work", "/home/x/work");
    i.add_module_subpath("work", "calc", "/elsewhere/calculations");
    let r = i.resolve_module_path(&["work", "calc", "tax", "estate"]);
    assert_eq!(r, Some(PathBuf::from("/elsewhere/calculations/tax/estate")));
}

#[test]
fn resolve_deep_segments_extend_hierarchy_under_top() {
    let i = Interpreter::new();
    i.add_module_path("work", "/home/x/work");
    let r = i.resolve_module_path(&["work", "calc", "tax", "estate"]);
    assert_eq!(r, Some(PathBuf::from("/home/x/work/calc/tax/estate")));
}

#[test]
fn resolve_unknown_top_returns_none() {
    let i = Interpreter::new();
    assert!(i.resolve_module_path(&["nope"]).is_none());
    assert!(i.resolve_module_path(&["nope", "more"]).is_none());
}

#[test]
fn resolve_empty_segments_returns_none() {
    let i = Interpreter::new();
    i.add_module_path("work", "/home/x/work");
    assert!(i.resolve_module_path(&[]).is_none());
}

#[test]
fn module_registry_is_shared_across_clones() {
    let i = Interpreter::new();
    let reg = i.module_registry();
    reg.borrow_mut().add("shared", "/shared/path");
    let paths = i.list_module_paths();
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].0, "shared");
}

#[test]
fn scan_dir_registers_folders_and_cord_files_by_name_and_nothing_hidden_or_of_another_kind() {
    let tmp = std::env::temp_dir().join(format!("acord-modtest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("spice")).unwrap();
    std::fs::create_dir_all(tmp.join("ring")).unwrap();
    std::fs::create_dir_all(tmp.join(".hidden")).unwrap();
    std::fs::write(tmp.join("notes.cord"), "pub fn cents(x) {\n    x\n}").unwrap();
    std::fs::write(tmp.join("readme.md"), "not a module").unwrap();

    let i = Interpreter::new();
    let n = i.scan_module_dir(&tmp).unwrap();
    let names: Vec<String> = i.list_module_paths().into_iter().map(|(n, _)| n).collect();
    assert_eq!((n, names), (3, vec!["notes".to_string(), "ring".to_string(), "spice".to_string()]));

    std::fs::remove_dir_all(&tmp).ok();
}

#[test]
fn module_paths_builtin_returns_struct_array() {
    let mut i = Interpreter::new();
    i.add_module_path("spice", "/opt/spice");
    i.add_module_path("ring", "/opt/ring");
    let v = i.eval("module_paths()").unwrap();
    let arr = match v { Value::Array(a) => a, _ => panic!("expected array") };
    assert_eq!(arr.len(), 2);
}

#[test]
fn module_subpaths_builtin_returns_struct_array() {
    let mut i = Interpreter::new();
    i.add_module_path("work", "/home/x/work");
    i.add_module_subpath("work", "calc", "/elsewhere/calc");
    let v = i.eval("module_subpaths()").unwrap();
    let arr = match v { Value::Array(a) => a, _ => panic!("expected array") };
    assert_eq!(arr.len(), 1);
}

#[test]
fn add_sub_overrides_last_wins() {
    let i = Interpreter::new();
    i.add_module_subpath("work", "calc", "/first");
    i.add_module_subpath("work", "calc", "/second");
    let subs = i.list_module_subpaths();
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].2, PathBuf::from("/second"));
}
