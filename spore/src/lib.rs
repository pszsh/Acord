#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod agent;
mod baseline;
mod built;
pub mod crates;
pub mod cordial;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod channel;
mod driver;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod jit;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod live;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod place;
pub mod profile;
mod session;
pub mod source;
mod toolchain;
mod wire;

const CALLS: &str = "SPORE_CALLS";

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use std::io::Write;
use std::path::{Path, PathBuf};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub use agent::{Placement, Running};
pub use baseline::Call;
pub use built::{built_library, shim_library};
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub use channel::{Listening, Offer, offered};
pub use driver::{Compiled, Request};
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub use jit::{Jit, Update};
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub use live::{Live, Outcome};
pub use session::Session;

pub fn compiled(manifest: &str, file: &str, text: &str) -> Result<bool, String> {
    let manifest = Path::new(manifest);
    let mut session = Session::open(manifest, None)?;
    let file = manifest.parent().ok_or_else(|| format!("{} has no folder", manifest.display()))?.join(file);
    Ok(session.compile(&file, text.to_owned())?.succeeded)
}

pub fn told(manifest: &str, file: &str, text: &str) -> Result<String, String> {
    let manifest = Path::new(manifest);
    let mut session = Session::open(manifest, None)?;
    let file = manifest.parent().ok_or_else(|| format!("{} has no folder", manifest.display()))?.join(file);
    let compiled = session.compile(&file, text.to_owned())?;
    Ok(compiled.said.first().and_then(|said| said.lines().next()).unwrap_or_default().to_owned())
}

fn copied(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let entry = entry.map_err(|e| format!("{}: {e}", from.display()))?;
        let (source, copy) = (entry.path(), to.join(entry.file_name()));
        match (entry.file_name() == "target", source.is_dir()) {
            (true, _) => {}
            (false, true) => copied(&source, &copy)?,
            (false, false) => {
                std::fs::copy(&source, &copy).map_err(|e| format!("{}: {e}", source.display()))?;
            }
        }
    }
    Ok(())
}

fn plot_session(plot: &Path) -> Result<Session, String> {
    Session::open(&plot.join("Cargo.toml"), Some(&plot.join("target")))
}

fn scratch_plot(plot: &Path) -> Result<PathBuf, String> {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let name = format!("spore-plot-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let to = std::env::temp_dir().join(name);
    copied(plot, &to)?;
    Ok(to)
}

pub fn edited_after_disk_write(plot: &str, edited: &str, text: &str, written: &str, written_text: &str) -> Result<bool, String> {
    let plot = scratch_plot(Path::new(plot))?;
    let mut session = plot_session(&plot)?;
    let written = plot.join(written);
    std::fs::write(&written, written_text).map_err(|e| format!("{}: {e}", written.display()))?;
    let succeeded = session.compile(&plot.join(edited), text.to_owned())?.succeeded;
    drop(session);
    std::fs::remove_dir_all(&plot).map_err(|e| format!("{}: {e}", plot.display()))?;
    Ok(succeeded)
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
unsafe extern "C" {
    fn dlopen(path: *const std::ffi::c_char, mode: i32) -> *mut std::ffi::c_void;
    fn dlsym(handle: *mut std::ffi::c_void, symbol: *const std::ffi::c_char) -> *mut std::ffi::c_void;
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const RTLD_NOW: i32 = 2;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn c_text(text: &str) -> Result<std::ffi::CString, String> {
    std::ffi::CString::new(text).map_err(|_| format!("{text} holds a NUL"))
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn opened(library: &Path) -> Result<usize, String> {
    let handle = unsafe { dlopen(c_text(&library.display().to_string())?.as_ptr(), RTLD_NOW) };
    match handle.is_null() {
        true => Err(format!("{} did not load", library.display())),
        false => Ok(handle as usize),
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn symbol(handle: usize, name: &str) -> Option<usize> {
    let name = c_text(name).ok()?;
    let address = unsafe { dlsym(handle as *mut std::ffi::c_void, name.as_ptr()) };
    (!address.is_null()).then_some(address as usize)
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn patched(plot: &str, edited: &str, called: &str, text: &str) -> Result<i32, String> {
    patched_at(plot, called, text, |_| Ok(vec![source::function_range(text, edited)?]))
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn edited(plot: &str, called: &str, text: &str) -> Result<i32, String> {
    patched_at(plot, called, text, |before| source::reach(before, text))
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn patched_at(plot: &str, called: &str, text: &str, places: impl FnOnce(&str) -> Result<Vec<std::ops::Range<usize>>, String>) -> Result<i32, String> {
    let crate_name = Path::new(plot).file_name().and_then(|name| name.to_str()).ok_or_else(|| format!("{plot} names no crate"))?.to_owned();
    let plot = scratch_plot(Path::new(plot))?;
    let file = plot.join("src/lib.rs");
    let before = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let places = places(&before)?;
    let mut session = plot_session(&plot)?;
    let library = session.artifact(&crate_name, "dylib")?.to_path_buf();
    let entry = symbol(opened(&library)?, called).ok_or_else(|| format!("{} exports no {called}", library.display()))?;
    let compiled = session.patch(&file, text.to_owned(), &places)?;
    if !compiled.succeeded {
        return Err("the edit did not compile".to_string());
    }
    if !compiled.missing.is_empty() {
        return Err(format!("the patch found no {}", compiled.missing.join(", ")));
    }
    let library = session.library(&file)?;
    let image = place::Image::containing(entry)?;
    for object in &compiled.objects {
        let bytes = std::fs::read(object).map_err(|e| format!("{}: {e}", object.display()))?;
        place::place(&bytes, &image, &library)?;
        std::fs::remove_file(object).map_err(|e| format!("{}: {e}", object.display()))?;
    }
    let called: extern "C" fn() -> i32 = unsafe { std::mem::transmute(entry) };
    let answer = called();
    drop(session);
    std::fs::remove_dir_all(&plot).map_err(|e| format!("{}: {e}", plot.display()))?;
    Ok(answer)
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn patched_running(plot: &str, edited: &str, text: &str) -> Result<String, String> {
    let crate_name = Path::new(plot).file_name().and_then(|name| name.to_str()).ok_or_else(|| format!("{plot} names no crate"))?.to_owned();
    let plot = scratch_plot(Path::new(plot))?;
    let mut session = plot_session(&plot)?;
    let mut command = std::process::Command::new(session.program(&crate_name)?);
    command.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
    let mut running = session.launched(command)?;
    let before = asked(&mut running)?;
    let file = plot.join("src/main.rs");
    let compiled = session.patch(&file, text.to_owned(), &[source::function_range(text, edited)?])?;
    if !compiled.succeeded {
        return Err(format!("the edit to {edited} did not compile"));
    }
    if !compiled.missing.is_empty() {
        return Err(format!("the patch found no {}", compiled.missing.join(", ")));
    }
    running.place(&compiled.objects, &session.libraries(&file)?)?;
    for object in &compiled.objects {
        std::fs::remove_file(object).map_err(|e| format!("{}: {e}", object.display()))?;
    }
    let after = asked(&mut running)?;
    drop(running);
    drop(session);
    std::fs::remove_dir_all(&plot).map_err(|e| format!("{}: {e}", plot.display()))?;
    Ok(format!("{before} then {after}"))
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn lived(plot: &str, text: &str) -> Result<String, String> {
    let crate_name = Path::new(plot).file_name().and_then(|name| name.to_str()).ok_or_else(|| format!("{plot} names no crate"))?.to_owned();
    let plot = scratch_plot(Path::new(plot))?;
    let mut live = Live::launched(&plot.join("Cargo.toml"), Some(&plot.join("target")), &crate_name, |program| {
        let mut command = std::process::Command::new(program);
        command.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
        command
    })?;
    let before = asked(live.running())?;
    let outcome = live.edited(&plot.join("src/main.rs"), text.to_owned())?;
    let after = asked(live.running())?;
    drop(live);
    std::fs::remove_dir_all(&plot).map_err(|e| format!("{}: {e}", plot.display()))?;
    Ok(format!("{before} then {after}, {outcome}"))
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn handed(text: &str, listening: bool) -> Result<String, String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let listener = Listening::open(move |offer| {
        let _ = sender.send(offer);
    })?;
    let kept = listening.then_some(listener);
    offered(Path::new("/spore/handed.rs"), text)?;
    let answer = match receiver.recv_timeout(std::time::Duration::from_secs(2)) {
        Ok(offer) => offer.map(|offer| format!("{} {}", offer.path.display(), offer.text)),
        Err(_) => Ok("nothing".to_string()),
    };
    drop(kept);
    answer
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn asked(running: &mut Running) -> Result<String, String> {
    let child = running.child();
    let input = child.stdin.as_mut().ok_or("the program has no input")?;
    input.write_all(b"\n").and_then(|()| input.flush()).map_err(|e| format!("the program stopped reading: {e}"))?;
    let output = child.stdout.as_mut().ok_or("the program has no output")?;
    let mut line = Vec::new();
    let mut byte = [0];
    while byte[0] != b'\n' {
        std::io::Read::read_exact(output, &mut byte).map_err(|e| format!("the program stopped answering: {e}"))?;
        line.push(byte[0]);
    }
    String::from_utf8(line).map(|line| line.trim_end().to_owned()).map_err(|e| format!("the program answered in something other than UTF-8: {e}"))
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn jitted(name: &str, first: &str, second: &str, changed: &str, called: &str) -> Result<i32, String> {
    let mut jit = Jit::open(name, "", first)?;
    let update = jit.update(second, &[changed.to_owned()])?;
    let called: extern "C" fn() -> i32 = unsafe { std::mem::transmute(jit.function(called)?) };
    Ok(called() * 10 + i32::from(update != Update::Patched))
}
