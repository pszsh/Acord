use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use acord_core::eval::evaluate_document_with_interp;
use acord_viewport::{EditorState, Spore};

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
}

const USES_LIBM: &str = "use crate::libm\nfn root(x) {\n    return crate::libm::sqrt(x)\n}\n/= root(16)\n";
const USES_ITOA: &str = "use crate::itoa\nfn root(x) {\n    return x\n}\n/= root(16)\n";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("spore-tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the scratch directory is created");
    dir
}

fn executable(path: &Path, text: &str) {
    std::fs::write(path, text).expect("the script is written");
    let mut permissions = std::fs::metadata(path).expect("the script exists").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    std::fs::set_permissions(path, permissions).expect("the script is executable");
}

fn recording_spore(dir: &Path) -> (PathBuf, PathBuf) {
    let stub = dir.join("no-cargo");
    std::fs::create_dir_all(&stub).expect("the stub's directory is created");
    executable(&stub.join("cargo"), "#!/bin/sh\necho cargo was started >&2\nexit 97\n");
    let log = dir.join("asked.log");
    let wrapper = dir.join("spore");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> {}\nPATH={}:$PATH\nexport PATH\nexec {} \"$@\"\n",
        log.display(),
        stub.display(),
        env!("CARGO_BIN_EXE_spore")
    );
    executable(&wrapper, &script);
    (wrapper, log)
}

fn asked(log: &Path) -> Vec<String> {
    std::fs::read_to_string(log).unwrap_or_default().lines().map(str::to_string).collect()
}

fn evaluated(editor: &EditorState, document: &str) -> Option<String> {
    let mut interp = editor.new_eval_interpreter();
    let done = evaluate_document_with_interp(&mut interp, document);
    match done.errors.is_empty() {
        true => done.results.last().map(|r| r.result.clone()),
        false => None,
    }
}

fn settled(editor: &mut EditorState, document: &str, wanted: &str) -> Option<String> {
    let started = Instant::now();
    loop {
        editor.tick();
        let found = evaluated(editor, document);
        if found.as_deref() == Some(wanted) || started.elapsed() > Duration::from_secs(600) {
            return found;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn manifest_names(cache: &Path, name: &str) -> bool {
    std::fs::read_to_string(cache.join("Cargo.toml")).unwrap_or_default().lines().any(|line| line.starts_with(&format!("{name} =")))
}

#[test]
fn a_note_s_crate_is_added_built_and_removed_through_spore_with_no_cargo() {
    let dir = scratch("crate-tier");
    let cache = dir.join("compilercache");
    let (wrapper, log) = recording_spore(&dir);
    let mut editor = EditorState::new();
    editor.set_crate_cache_dir(&cache);
    editor.set_spore(Spore::At(wrapper));
    editor.load_doc(USES_LIBM);
    is(
        (settled(&mut editor, USES_LIBM, "4"), asked(&log), manifest_names(&cache, "libm")),
        (Some("4".to_string()), ["add libm", "build --llvm acord_compilercache", "build --llvm acord_compilercache"].map(str::to_string).to_vec(), true),
        "a note calling libm's sqrt, and what the editor asked spore for",
    )
    .expect("the editor has spore add libm, build the probe shim and the real one with the glue on LLVM, and the note computes through the crate");

    editor.load_doc(USES_ITOA);
    is(
        (settled(&mut editor, USES_ITOA, "16"), asked(&log)[3..6].to_vec(), manifest_names(&cache, "libm"), manifest_names(&cache, "itoa")),
        (Some("16".to_string()), ["clean libm", "remove libm", "add itoa"].map(str::to_string).to_vec(), false, true),
        "the same editor after the note uses itoa instead of libm",
    )
    .expect("the crate the note no longer names is cleaned out of the build and removed from the cache's manifest, and the one it names now is added");
    std::fs::remove_dir_all(&dir).ok();
}
