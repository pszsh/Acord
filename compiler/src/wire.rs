use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub const COMPILE: u32 = 1;

/// a compiler call as `cordial-driver` records it: arguments, folder and environment.
#[derive(Clone)]
pub struct Call {
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

pub struct Reply {
    pub failed: bool,
    pub diagnostics: String,
}

fn read_u32(input: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_text(input: &mut impl Read) -> io::Result<String> {
    let mut bytes = vec![0; read_u32(input)? as usize];
    input.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn read_texts(input: &mut impl Read) -> io::Result<Vec<String>> {
    (0..read_u32(input)?).map(|_| read_text(input)).collect()
}

fn write_u32(output: &mut Vec<u8>, value: usize) {
    let value = u32::try_from(value).expect("a request's lengths fit a u32");
    output.extend_from_slice(&value.to_le_bytes());
}

fn write_text(output: &mut Vec<u8>, text: &str) {
    write_u32(output, text.len());
    output.extend_from_slice(text.as_bytes());
}

impl Call {
    pub fn read(recorded: &Path) -> Result<Call, String> {
        let bytes = std::fs::read(recorded).map_err(|e| format!("{}: {e}", recorded.display()))?;
        let mut input = bytes.as_slice();
        let read = |input: &mut &[u8]| -> io::Result<Call> {
            let args = read_texts(input)?;
            let cwd = PathBuf::from(read_text(input)?);
            let env = (0..read_u32(input)?).map(|_| Ok((read_text(input)?, read_text(input)?))).collect::<io::Result<_>>()?;
            Ok(Call { args, cwd, env })
        };
        read(&mut input).map_err(|e| format!("{} is not a recorded compiler call: {e}", recorded.display()))
    }

    fn written(&self, output: &mut Vec<u8>) {
        write_u32(output, self.args.len());
        for arg in &self.args {
            write_text(output, arg);
        }
        write_text(output, &self.cwd.display().to_string());
        write_u32(output, self.env.len());
        for (key, value) in &self.env {
            write_text(output, key);
            write_text(output, value);
        }
    }

    pub fn argument(&self, flag: &str) -> Option<&str> {
        self.args.windows(2).find(|pair| pair[0] == flag).map(|pair| pair[1].as_str())
    }

    pub fn on_baseline(&self, baseline: crate::Baseline) -> Call {
        let mut args = self.args.clone();
        args.push(format!("-Zcordial-baseline={}", baseline.name()));
        Call { args, ..self.clone() }
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub fn emitting_objects(&self, folder: &Path) -> Call {
        let incremental = format!("incremental={}", folder.join("incremental").display());
        let args = self
            .args
            .iter()
            .zip(std::iter::once(None).chain(self.args.iter().map(Some)))
            .map(|(arg, before)| match (before.map(String::as_str), arg.as_str()) {
                (_, emit) if emit.starts_with("--emit=") => "--emit=obj".to_string(),
                (Some("--out-dir"), _) => folder.display().to_string(),
                (Some("-C"), option) if option.starts_with("incremental=") => incremental.clone(),
                _ => arg.clone(),
            })
            .collect();
        Call { args, ..self.clone() }
    }

    pub fn codegen(&self, option: &str) -> Option<&str> {
        let prefix = format!("{option}=");
        self.args.windows(2).filter(|pair| pair[0] == "-C").find_map(|pair| pair[1].strip_prefix(prefix.as_str()))
    }
}

pub fn request(kind: u32, call: &Call, buffers: &[(&Path, &str)]) -> Vec<u8> {
    let mut output = Vec::new();
    write_u32(&mut output, kind as usize);
    call.written(&mut output);
    write_u32(&mut output, buffers.len());
    for (path, text) in buffers {
        write_text(&mut output, &path.display().to_string());
        write_text(&mut output, text);
    }
    output
}

pub fn sent(input: &mut impl Write, request: &[u8]) -> io::Result<()> {
    input.write_all(request)?;
    input.flush()
}

pub fn reply(output: &mut impl Read) -> io::Result<Reply> {
    let failed = read_u32(output)? != 0;
    read_texts(output)?;
    let diagnostics = read_text(output)?;
    Ok(Reply { failed, diagnostics })
}
