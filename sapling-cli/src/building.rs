use std::path::{Path, PathBuf};

pub struct Asked<'a> {
    pub workspace: &'a Path,
    pub manifest: &'a Path,
    pub into: &'a Path,
    pub carried: Option<&'a crate::prepare::Carried>,
}

pub fn library(asked: &Asked) -> Result<PathBuf, String> {
    let mut cargo = std::process::Command::new("cargo");
    if let Some(carried) = asked.carried {
        carried.onto(&mut cargo);
    }
    cargo.current_dir(asked.workspace).env("CARGO_TARGET_DIR", asked.into).env_remove("CARGO_BUILD_TARGET_DIR");
    acord_scion::crate_shim::built_library(cargo, asked.manifest, spore::profile::Profile::Tested)
}
