use std::io::{BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc;
use std::time::Duration;

use crate::built::{self, Sources};
use crate::toolchain::Toolchain;
use crate::wire;

const MANIFEST: &str = "[package]\nname = \"spore-agent\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[lib]\ncrate-type = [\"cdylib\"]\npath = \"lib.rs\"\n\n[workspace]\n";
const AGENT: Sources = Sources {
    kind: "agent",
    product: "libspore_agent.dylib",
    files: &[
        ("Cargo.toml", MANIFEST),
        ("lib.rs", include_str!("../agent/lib.rs")),
        ("wire.rs", include_str!("wire.rs")),
        ("place/mod.rs", include_str!("place/mod.rs")),
        ("place/archive.rs", include_str!("place/archive.rs")),
        ("place/arm64.rs", include_str!("place/arm64.rs")),
        ("place/image.rs", include_str!("place/image.rs")),
        ("place/library.rs", include_str!("place/library.rs")),
        ("place/memory.rs", include_str!("place/memory.rs")),
        ("place/object.rs", include_str!("place/object.rs")),
        ("place/tls.rs", include_str!("place/tls.rs")),
        ("place/unwind.rs", include_str!("place/unwind.rs")),
    ],
};
const SOCKET: &str = "SPORE_AGENT_SOCKET";
const INSERTED: &str = "DYLD_INSERT_LIBRARIES";
const PLACED: u32 = 0;
const CONNECTING: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq, Eq)]
pub struct Placement {
    pub replaced: usize,
    pub added: Vec<String>,
}

pub struct Running {
    child: Child,
    output: UnixStream,
    input: BufReader<UnixStream>,
    socket: PathBuf,
}

fn socket_path() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("spore-agent-{}-{next}.sock", std::process::id()))
}

fn connected(listener: UnixListener, socket: &Path, child: &mut Child) -> Result<UnixStream, String> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || sender.send(listener.accept().map(|(stream, _)| stream)));
    match receiver.recv_timeout(CONNECTING) {
        Ok(Ok(stream)) => Ok(stream),
        Ok(Err(e)) => Err(format!("spore's agent did not connect: {e}")),
        Err(_) => {
            let _ = UnixStream::connect(socket);
            let exited = child.try_wait().ok().flatten();
            let _ = child.kill();
            Err(match exited {
                Some(status) => format!("the program exited ({status}) before spore's agent connected"),
                None => format!("spore's agent did not connect within {} s", CONNECTING.as_secs()),
            })
        }
    }
}

impl Running {
    pub fn launched(mut command: Command, toolchain: &Toolchain) -> Result<Running, String> {
        let agent = built::built(&AGENT, toolchain)?;
        let socket = socket_path();
        let listener = UnixListener::bind(&socket).map_err(|e| format!("{}: {e}", socket.display()))?;
        let mut child = command
            .env(INSERTED, &agent)
            .env(SOCKET, &socket)
            .spawn()
            .map_err(|e| format!("{:?} could not be started: {e}", command.get_program()))?;
        let output = connected(listener, &socket, &mut child)?;
        let input = BufReader::new(output.try_clone().map_err(|e| format!("{}: {e}", socket.display()))?);
        Ok(Running { child, output, input, socket })
    }

    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    pub fn child(&mut self) -> &mut Child {
        &mut self.child
    }

    pub fn place(&mut self, objects: &[PathBuf], archives: &[PathBuf]) -> Result<Placement, String> {
        let objects: Vec<String> = objects.iter().map(|path| path.display().to_string()).collect();
        let archives: Vec<String> = archives.iter().map(|path| path.display().to_string()).collect();
        let mut request = Vec::new();
        wire::put_texts(&mut request, objects.iter().map(String::as_str));
        wire::put_texts(&mut request, archives.iter().map(String::as_str));
        self.output.write_all(&request).map_err(|e| format!("spore's agent is gone: {e}"))?;
        let gone = |e: String| format!("spore's agent's answer is cut short: {e}");
        match wire::read_u32(&mut self.input).map_err(gone)? {
            PLACED => {
                let replaced = wire::read_u32(&mut self.input).map_err(gone)? as usize;
                let added = wire::read_texts(&mut self.input).map_err(gone)?;
                Ok(Placement { replaced, added })
            }
            _ => Err(wire::read_text(&mut self.input).map_err(gone)?),
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_file(&self.socket);
    }
}
