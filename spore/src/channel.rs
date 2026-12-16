use std::io::Write;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use crate::wire;

fn folder() -> Result<PathBuf, String> {
    Ok(crate::built::home()?.join("live"))
}

pub struct Offer {
    pub path: PathBuf,
    pub text: String,
}

pub struct Listening {
    socket: PathBuf,
}

impl Listening {
    pub fn open(mut offered: impl FnMut(Result<Offer, String>) + Send + 'static) -> Result<Listening, String> {
        let folder = folder()?;
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let socket = folder.join(format!("{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).map_err(|e| format!("{}: {e}", socket.display()))?;
        std::thread::Builder::new()
            .name("spore-offers".to_string())
            .spawn(move || {
                for mut stream in listener.incoming().map_while(Result::ok) {
                    let read = wire::read_text(&mut stream).and_then(|path| Ok(Offer { path: PathBuf::from(path), text: wire::read_text(&mut stream)? }));
                    offered(read.map_err(|e| format!("an editor offered a buffer spore could not read: {e}")));
                }
            })
            .map_err(|e| format!("spore could not start listening for buffers: {e}"))?;
        Ok(Listening { socket })
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

pub fn offered(path: &Path, text: &str) -> Result<(), String> {
    let folder = folder()?;
    let Ok(entries) = std::fs::read_dir(&folder) else { return Ok(()) };
    let mut message = Vec::new();
    wire::put_text(&mut message, &path.display().to_string());
    wire::put_text(&mut message, text);
    for socket in entries.filter_map(Result::ok).map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|e| e == "sock")) {
        match UnixStream::connect(&socket) {
            Ok(mut stream) => stream.write_all(&message).map_err(|e| format!("{}: {e}", socket.display()))?,
            Err(_) => std::fs::remove_file(&socket).map_err(|e| format!("{}: {e}", socket.display()))?,
        }
    }
    Ok(())
}
