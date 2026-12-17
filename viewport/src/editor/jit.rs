#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn offered(path: std::path::PathBuf, text: String) {
    std::thread::spawn(move || {
        if let Err(why) = spore::offered(&path, &text) {
            eprintln!("acord: {why}");
        }
    });
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub fn offered(_path: std::path::PathBuf, _text: String) {}

pub fn jitted(document: &str, woken: bool) -> String {
    let (wake, waking) = std::sync::mpsc::channel();
    let mut editor = super::EditorState::new();
    editor.load_doc(document);
    editor.start_jit(move || {
        let _ = wake.send(());
    });
    editor.maybe_trigger_compile();
    editor.run_eval();
    let asked = waking.try_recv().is_ok();
    if woken && asked {
        editor.compiled_arrived();
    }
    let jit = editor.jit.as_ref().expect("the JIT was just started");
    let shown: Vec<&str> = editor.eval_results.iter().map(|result| result.text.as_str()).collect();
    format!("{} {}", shown.join(", "), jit.status().unwrap_or_else(|| "nothing to compile".to_string()))
}
