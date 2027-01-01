use std::os::unix::fs::PermissionsExt;

use crate::places::{replace, Made};

pub fn replaced_mode(made: Made) -> Result<String, String> {
    let path = std::env::temp_dir().join(format!("acord-mode-{}", std::process::id()));
    replace(&path, b"new", made)?;
    let mode = std::fs::metadata(&path).map_err(|why| format!("{}: {why}", path.display()))?.permissions().mode() & 0o777;
    std::fs::remove_file(&path).map_err(|why| format!("{}: {why}", path.display()))?;
    Ok(format!("{mode:o}"))
}
