pub mod place;
pub mod wire;

use std::collections::HashMap;
use std::io::{BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

const SOCKET: &str = "SPORE_AGENT_SOCKET";
const INSERTED: &str = "DYLD_INSERT_LIBRARIES";
const PLACED: u32 = 0;
const REFUSED: u32 = 1;

#[used]
#[unsafe(link_section = "__DATA,__mod_init_func")]
static STARTED: extern "C" fn() = started;

extern "C" fn started() {
    let Some(socket) = std::env::var_os(SOCKET) else { return };
    unsafe {
        std::env::remove_var(SOCKET);
        std::env::remove_var(INSERTED);
    }
    let socket = PathBuf::from(socket);
    let stream = UnixStream::connect(&socket).unwrap_or_else(|e| panic!("spore's agent could not reach {}: {e}", socket.display()));
    std::thread::Builder::new()
        .name("spore-agent".to_string())
        .spawn(move || served(stream))
        .expect("spore's agent starts its thread");
}

struct Placing {
    image: Result<place::Image, String>,
    libraries: HashMap<Vec<String>, place::Library>,
}

impl Placing {
    fn placed(&mut self, objects: &[String], archives: Vec<String>) -> Result<(usize, Vec<String>), String> {
        if !self.libraries.contains_key(&archives) {
            let paths: Vec<PathBuf> = archives.iter().map(PathBuf::from).collect();
            let library = place::Library::of(&paths)?;
            self.libraries.insert(archives.clone(), library);
        }
        let image = self.image.as_ref().map_err(Clone::clone)?;
        let library = &self.libraries[&archives];
        let (mut replaced, mut added) = (0, Vec::new());
        for object in objects {
            let bytes = std::fs::read(object).map_err(|e| format!("{object}: {e}"))?;
            let placed = place::place(&bytes, image, library)?;
            replaced += placed.replaced;
            added.extend(placed.added);
        }
        Ok((replaced, added))
    }
}

fn reply(placed: Result<(usize, Vec<String>), String>) -> Vec<u8> {
    let mut reply = Vec::new();
    match placed {
        Ok((replaced, added)) => {
            wire::put_u32(&mut reply, PLACED);
            wire::put_u32(&mut reply, replaced as u32);
            wire::put_texts(&mut reply, added.iter().map(String::as_str));
        }
        Err(why) => {
            wire::put_u32(&mut reply, REFUSED);
            wire::put_text(&mut reply, &why);
        }
    }
    reply
}

fn served(stream: UnixStream) {
    let mut input = BufReader::new(stream.try_clone().expect("spore's agent reads the socket it writes"));
    let mut output = stream;
    let program = std::env::current_exe().map_err(|e| format!("spore's agent could not find its program: {e}"));
    let image = program.and_then(|program| place::Image::loaded_from(&program));
    let mut placing = Placing { image, libraries: HashMap::new() };
    while let Ok(objects) = wire::read_texts(&mut input) {
        let archives = wire::read_texts(&mut input).expect("spore sends the libraries with the objects");
        let answer = reply(placing.placed(&objects, archives));
        output.write_all(&answer).expect("spore is listening");
    }
}
