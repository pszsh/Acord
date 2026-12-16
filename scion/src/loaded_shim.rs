use crate::foreign::Symbols;

pub struct LoadedShim {
    lib: std::sync::Arc<dyn Symbols>,
    symbols: Vec<(String, *const u8)>,
    path: std::path::PathBuf,
}

impl LoadedShim {
    pub fn layer(&self) -> crate::foreign::CrateLayer {
        crate::foreign::CrateLayer::new(self.lib.clone(), self.mangled().into())
    }

    /// the staged artifact this was loaded from, reloadable on any thread.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn library(&self) -> std::sync::Arc<dyn Symbols> {
        self.lib.clone()
    }

    pub fn symbols(&self) -> &[(String, *const u8)] {
        &self.symbols
    }

    pub fn mangled(&self) -> Vec<String> {
        self.symbols.iter().map(|(m, _)| m.clone()).collect()
    }

    pub fn load(path: &std::path::Path, mangled: &[String]) -> Result<Self, String> {
        let lib: std::sync::Arc<dyn Symbols> =
            std::sync::Arc::new(unsafe { libloading::Library::new(path) }.map_err(|e| e.to_string())?);
        let mut symbols = Vec::new();
        for m in mangled {
            let ptr = lib.address(m).ok_or_else(|| format!("{m}: {} does not define it", path.display()))?;
            symbols.push((m.clone(), ptr));
        }
        Ok(LoadedShim { lib, symbols, path: path.to_path_buf() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_cdylib(dir: &std::path::Path, name: &str, sym: &str) -> Option<std::path::PathBuf> {
        let src = dir.join(format!("{name}.rs"));
        std::fs::write(
            &src,
            format!("#[no_mangle]\npub extern \"C\" fn {sym}() -> u8 {{ 7 }}\n"),
        )
        .unwrap();
        let out = dir.join(if cfg!(target_os = "windows") {
            format!("{name}.dll")
        } else if cfg!(target_os = "macos") {
            format!("lib{name}.dylib")
        } else {
            format!("lib{name}.so")
        });
        let build = crate::crate_shim::shim_rustc()
            .args(["--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg("--crate-name")
            .arg(name)
            .arg(&src)
            .arg("-o")
            .arg(&out)
            .env_remove("CARGO_TARGET_DIR")
            .output()
            .ok()?;
        build.status.success().then_some(out)
    }

    #[test]
    #[ignore = "rustc-compiles two cdylibs and pins how a shim path may be reused; run with --ignored"]
    fn an_artifact_path_serves_the_new_image_when_the_old_file_is_unlinked_first() {
        let dir = std::env::temp_dir().join(format!("acord-stalepath-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let Some(probe) = build_cdylib(&dir, "probeshim", "acord__probe_only") else {
            std::fs::remove_dir_all(&dir).ok();
            return;
        };
        let Some(real) = build_cdylib(&dir, "realshim", "acord__wrapper_sym") else {
            std::fs::remove_dir_all(&dir).ok();
            return;
        };

        let shared = dir.join(if cfg!(target_os = "windows") {
            "acord_compilercache.dll"
        } else if cfg!(target_os = "macos") {
            "libacord_compilercache.dylib"
        } else {
            "libacord_compilercache.so"
        });

        std::fs::copy(&probe, &shared).unwrap();
        let first = LoadedShim::load(&shared, &["acord__probe_only".to_string()]);
        assert!(first.is_ok(), "probe build should load: {:?}", first.err());

        std::fs::remove_file(&shared).unwrap();
        std::fs::copy(&real, &shared).unwrap();
        let reused = LoadedShim::load(&shared, &["acord__wrapper_sym".to_string()]);
        assert!(
            reused.is_ok(),
            "unlinking before rewriting gives the path a new inode, so the new image loads: {:?}",
            reused.err()
        );
        let stale_symbol = LoadedShim::load(&shared, &["acord__probe_only".to_string()]);
        assert!(
            stale_symbol.is_err(),
            "the reused path must serve the image written last, not the one it first loaded"
        );

        let staged = dir.join(format!("acord_shim_{:016x}.dylib", 0xabcdu64));
        std::fs::copy(&real, &staged).unwrap();
        let fresh = LoadedShim::load(&staged, &["acord__wrapper_sym".to_string()]);
        assert!(fresh.is_ok(), "a path of its own must load: {:?}", fresh.err());

        drop(first);
        drop(fresh);
        std::fs::remove_dir_all(&dir).ok();
    }
}
