const MH_MAGIC_64: u32 = 0xfeed_facf;
const MH_OBJECT: u32 = 1;
const LC_SEGMENT_64: u32 = 0x19;
const LC_SYMTAB: u32 = 0x2;
const N_STAB: u8 = 0xe0;
const N_TYPE: u8 = 0x0e;
const N_SECT: u8 = 0x0e;
const N_UNDF: u8 = 0x00;
pub const N_EXT: u8 = 0x01;

pub struct Section {
    pub segment: String,
    pub name: String,
    pub address: u64,
    pub size: u64,
    pub offset: u32,
    pub align: u32,
    pub relocations_at: u32,
    pub relocations: u32,
    pub flags: u32,
}

pub const S_ATTR_PURE_INSTRUCTIONS: u32 = 0x8000_0000;
pub const S_ATTR_SOME_INSTRUCTIONS: u32 = 0x0000_0400;
pub const S_ATTR_DEBUG: u32 = 0x0200_0000;
pub const S_ZEROFILL: u32 = 0x1;
pub const S_GB_ZEROFILL: u32 = 0xc;
pub const S_THREAD_LOCAL_REGULAR: u32 = 0x11;
pub const S_THREAD_LOCAL_ZEROFILL: u32 = 0x12;
pub const S_THREAD_LOCAL_VARIABLES: u32 = 0x13;
pub const S_THREAD_LOCAL_INIT_FUNCTION_POINTERS: u32 = 0x15;
pub const S_MOD_INIT_FUNC_POINTERS: u32 = 0x9;

impl Section {
    pub fn kind(&self) -> u32 {
        self.flags & 0xff
    }

    pub fn is_code(&self) -> bool {
        self.flags & (S_ATTR_PURE_INSTRUCTIONS | S_ATTR_SOME_INSTRUCTIONS) != 0
    }

    pub fn is(&self, segment: &str, name: &str) -> bool {
        self.segment == segment && self.name == name
    }
}

pub struct Symbol {
    pub name: String,
    pub external: bool,
    pub section: Option<usize>,
    pub value: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct Relocation {
    pub address: u32,
    pub symbol: u32,
    pub pc_relative: bool,
    pub length: u8,
    pub external: bool,
    pub kind: u8,
}

pub struct Object<'a> {
    pub bytes: &'a [u8],
    pub sections: Vec<Section>,
    pub symbols: Vec<Symbol>,
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, String> {
    bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().expect("four bytes"))).ok_or_else(|| format!("the object ends before byte {at}"))
}

fn u64_at(bytes: &[u8], at: usize) -> Result<u64, String> {
    bytes.get(at..at + 8).map(|b| u64::from_le_bytes(b.try_into().expect("eight bytes"))).ok_or_else(|| format!("the object ends before byte {at}"))
}

fn name_at(bytes: &[u8], at: usize, width: usize) -> Result<String, String> {
    let raw = bytes.get(at..at + width).ok_or_else(|| format!("the object ends before byte {at}"))?;
    let end = raw.iter().position(|b| *b == 0).unwrap_or(width);
    Ok(String::from_utf8_lossy(&raw[..end]).into_owned())
}

fn c_string(bytes: &[u8], at: usize) -> Result<String, String> {
    let rest = bytes.get(at..).ok_or_else(|| format!("a symbol's name starts past the object's end, at {at}"))?;
    let end = rest.iter().position(|b| *b == 0).ok_or("a symbol's name never ends")?;
    Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
}

impl<'a> Object<'a> {
    pub fn read(bytes: &'a [u8]) -> Result<Object<'a>, String> {
        if u32_at(bytes, 0)? != MH_MAGIC_64 || u32_at(bytes, 12)? != MH_OBJECT {
            return Err("the object is not a 64-bit Mach-O object".to_string());
        }
        let commands = u32_at(bytes, 16)? as usize;
        let mut at = 32;
        let mut sections = Vec::new();
        let mut symbols = Vec::new();
        for _ in 0..commands {
            let (command, size) = (u32_at(bytes, at)?, u32_at(bytes, at + 4)? as usize);
            match command {
                LC_SEGMENT_64 => {
                    let count = u32_at(bytes, at + 64)? as usize;
                    for index in 0..count {
                        let s = at + 72 + index * 80;
                        sections.push(Section {
                            name: name_at(bytes, s, 16)?,
                            segment: name_at(bytes, s + 16, 16)?,
                            address: u64_at(bytes, s + 32)?,
                            size: u64_at(bytes, s + 40)?,
                            offset: u32_at(bytes, s + 48)?,
                            align: u32_at(bytes, s + 52)?,
                            relocations_at: u32_at(bytes, s + 56)?,
                            relocations: u32_at(bytes, s + 60)?,
                            flags: u32_at(bytes, s + 64)?,
                        });
                    }
                }
                LC_SYMTAB => {
                    let (table, count, strings) = (u32_at(bytes, at + 8)? as usize, u32_at(bytes, at + 12)? as usize, u32_at(bytes, at + 16)? as usize);
                    for index in 0..count {
                        let entry = table + index * 16;
                        let kind = *bytes.get(entry + 4).ok_or("the symbol table runs past the object's end")?;
                        let section = match kind & N_TYPE {
                            _ if kind & N_STAB != 0 => None,
                            N_SECT => Some(*bytes.get(entry + 5).ok_or("the symbol table runs past the object's end")? as usize - 1),
                            N_UNDF => None,
                            other => return Err(format!("the object holds a symbol of type {other:#x}, which the placer does not place")),
                        };
                        symbols.push(Symbol {
                            name: c_string(bytes, strings + u32_at(bytes, entry)? as usize)?,
                            external: kind & N_EXT != 0,
                            section,
                            value: u64_at(bytes, entry + 8)?,
                        });
                    }
                }
                _ => {}
            }
            at += size;
        }
        Ok(Object { bytes, sections, symbols })
    }

    pub fn contents(&self, section: &Section) -> Result<&'a [u8], String> {
        let at = section.offset as usize;
        self.bytes.get(at..at + section.size as usize).ok_or_else(|| format!("{},{} runs past the object's end", section.segment, section.name))
    }

    pub fn relocations(&self, section: &Section) -> Result<Vec<Relocation>, String> {
        (0..section.relocations as usize)
            .map(|index| {
                let at = section.relocations_at as usize + index * 8;
                let packed = u32_at(self.bytes, at + 4)?;
                Ok(Relocation {
                    address: u32_at(self.bytes, at)?,
                    symbol: packed & 0x00ff_ffff,
                    pc_relative: packed >> 24 & 1 == 1,
                    length: (packed >> 25 & 3) as u8,
                    external: packed >> 27 & 1 == 1,
                    kind: (packed >> 28) as u8,
                })
            })
            .collect()
    }
}
