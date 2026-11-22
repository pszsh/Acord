use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    let foundry = Path::new(env!("CARGO_MANIFEST_DIR")).join("../foundry");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR for a build script"));
    println!("cargo::rerun-if-changed={}", foundry.join("src").display());
    let licence = foundry.join("../LICENCE");
    println!("cargo::rerun-if-changed={}", licence.display());
    let licence = std::fs::read_to_string(&licence).unwrap_or_else(|why| panic!("{}: {why}", licence.display()));
    let fonts: Vec<(&str, awoff2::Sfnt)> = foundry::drawn(&licence);
    let mut listing = format!("pub const BUNDLED: [&[u8]; {}] = [\n", fonts.len());
    for (file, font) in &fonts {
        let written = out.join(format!("{file}.woff2"));
        std::fs::write(&written, awoff2::encode(font)).unwrap_or_else(|why| panic!("{}: {why}", written.display()));
        writeln!(listing, "    include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{file}.woff2\")),").expect("writing to a string");
    }
    listing.push_str("];\n");
    writeln!(listing, "pub const BUNDLED_FILES: [&str; {}] = [", fonts.len()).expect("writing to a string");
    for (file, _) in &fonts {
        writeln!(listing, "    {file:?},").expect("writing to a string");
    }
    listing.push_str("];\n");
    std::fs::write(out.join("bundled.rs"), listing).expect("the bundled font listing writes");
}
