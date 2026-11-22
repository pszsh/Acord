pub const WINDOWS: u16 = 3;
pub const UNICODE_BMP: u16 = 1;
pub const ENGLISH_US: u16 = 0x409;

pub const COPYRIGHT: u16 = 0;
pub const FAMILY: u16 = 1;
pub const SUBFAMILY: u16 = 2;
pub const UNIQUE: u16 = 3;
pub const FULL_NAME: u16 = 4;
pub const VERSION_ID: u16 = 5;
pub const POSTSCRIPT: u16 = 6;
pub const LICENCE: u16 = 13;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub platform: u16,
    pub encoding: u16,
    pub language: u16,
    pub id: u16,
    pub bytes: Vec<u8>,
}

impl Record {
    pub fn windows(id: u16, text: &str) -> Record {
        Record { platform: WINDOWS, encoding: UNICODE_BMP, language: ENGLISH_US, id, bytes: text.encode_utf16().flat_map(u16::to_be_bytes).collect() }
    }
}

pub fn name_table(mut records: Vec<Record>) -> Vec<u8> {
    records.sort_by_key(|r| (r.platform, r.encoding, r.language, r.id));
    let mut directory = Vec::new();
    let mut strings = Vec::new();
    for record in &records {
        for field in [record.platform, record.encoding, record.language, record.id, record.bytes.len() as u16, strings.len() as u16] {
            directory.extend_from_slice(&field.to_be_bytes());
        }
        strings.extend_from_slice(&record.bytes);
    }
    let mut table = Vec::new();
    for field in [0, records.len() as u16, 6 + directory.len() as u16] {
        table.extend_from_slice(&field.to_be_bytes());
    }
    table.extend_from_slice(&directory);
    table.extend_from_slice(&strings);
    table
}
