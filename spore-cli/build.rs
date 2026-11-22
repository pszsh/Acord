use std::fs::File;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;

const CARRIED: [&str; 11] = [
    "vendor/rustc_codegen_cranelift",
    "vendor/cranelift-codegen",
    "vendor/cranelift-codegen-meta",
    "vendor/cranelift-assembler-x64",
    "vendor/cranelift-assembler-x64-meta",
    "vendor/cranelift-reader",
    "vendor/regalloc2",
    "clif-optimize",
    "clif-module",
    "sapling",
    "LICENCE",
];

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo names the manifest directory"));
    let root = manifest.parent().expect("spore-cli sits inside Acord's workspace");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo names the output directory")).join("backend.tar.gz");
    let file = File::create(&out).expect("the build script writes the carried code generator");
    let mut archive = tar::Builder::new(GzEncoder::new(file, Compression::best()));
    for part in CARRIED {
        let path = root.join(part);
        println!("cargo::rerun-if-changed={}", path.display());
        for file in files(&path) {
            let name = file.strip_prefix(root).expect("every carried file sits inside Acord's workspace");
            let bytes = std::fs::read(&file).expect("every carried file is readable");
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(0);
            archive.append_data(&mut header, name, bytes.as_slice()).expect("the archive takes every carried file");
        }
    }
    archive.into_inner().and_then(GzEncoder::finish).expect("the carried code generator is written");
}

fn files(path: &Path) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path.to_path_buf()];
    }
    let mut found = Vec::new();
    let mut pending = vec![path.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = std::fs::read_dir(&dir).expect("every carried directory is readable");
        for entry in entries {
            let entry = entry.expect("every carried directory lists");
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || name == "target" {
                continue;
            }
            let kind = entry.file_type().expect("every carried entry has a type");
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                found.push(entry.path());
            }
        }
    }
    found.sort();
    found
}
