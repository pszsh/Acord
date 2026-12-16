use std::ops::Range;

const MAGIC: &[u8] = b"!<arch>\n";
const HEADER: usize = 60;
const LONG_NAMES: &str = "//";

pub struct Member {
    pub name: String,
    pub bytes: Range<usize>,
}

fn field(bytes: &[u8], range: Range<usize>) -> String {
    String::from_utf8_lossy(&bytes[range]).trim_end().to_string()
}

pub fn members(bytes: &[u8]) -> Result<Vec<Member>, String> {
    if !bytes.starts_with(MAGIC) {
        return Err("it is not an ar archive".to_string());
    }
    let mut at = MAGIC.len();
    let mut long_names: Option<Range<usize>> = None;
    let mut members = Vec::new();
    while at + HEADER <= bytes.len() {
        let header = &bytes[at..at + HEADER];
        let name = field(header, 0..16);
        let size: usize = field(header, 48..58).parse().map_err(|_| format!("a member's size at byte {at} is not a number"))?;
        let data = at + HEADER..at + HEADER + size;
        if data.end > bytes.len() {
            return Err(format!("a member at byte {at} runs past the archive's end"));
        }
        at = data.end + data.end % 2;
        if name == LONG_NAMES {
            long_names = Some(data);
            continue;
        }
        let (name, data) = match name.as_str() {
            "/" | "__.SYMDEF" | "__.SYMDEF SORTED" => continue,
            bsd if bsd.starts_with("#1/") => {
                let length: usize = bsd[3..].parse().map_err(|_| format!("a member's name length at byte {} is not a number", data.start))?;
                let named = String::from_utf8_lossy(&bytes[data.start..data.start + length]).trim_end_matches('\0').to_string();
                (named, data.start + length..data.end)
            }
            gnu if gnu.starts_with('/') => {
                let offset: usize = gnu[1..].parse().map_err(|_| format!("a member's long name at byte {} is not a number", data.start))?;
                let table = long_names.clone().ok_or("a member names the long-name table before it")?;
                let rest = &bytes[table.start + offset..table.end];
                let end = rest.iter().position(|b| *b == b'/' || *b == b'\n').unwrap_or(rest.len());
                (String::from_utf8_lossy(&rest[..end]).into_owned(), data)
            }
            short => (short.trim_end_matches('/').to_string(), data),
        };
        if name.starts_with("__.SYMDEF") {
            continue;
        }
        members.push(Member { name, bytes: data });
    }
    Ok(members)
}
