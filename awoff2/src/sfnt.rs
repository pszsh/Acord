use crate::{table_checksum, Cursor, Error};

const CHECKSUM_MAGIC: u32 = 0xB1B0_AFBA;
const HEAD_ADJUSTMENT: std::ops::Range<usize> = 8..12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sfnt {
    pub flavor: u32,
    pub tables: Vec<([u8; 4], Vec<u8>)>,
}

impl Sfnt {
    pub fn table(&self, tag: &[u8; 4]) -> Option<&[u8]> {
        self.tables.iter().find(|(t, _)| t == tag).map(|(_, data)| data.as_slice())
    }

    pub fn set(&mut self, tag: [u8; 4], data: Vec<u8>) {
        match self.tables.iter_mut().find(|(t, _)| *t == tag) {
            Some((_, old)) => *old = data,
            None => self.tables.push((tag, data)),
        }
    }

    pub fn remove(&mut self, tag: &[u8; 4]) {
        self.tables.retain(|(t, _)| t != tag);
    }
}

pub fn read(data: &[u8]) -> Result<Sfnt, Error> {
    let mut cursor = Cursor { bytes: data, at: 0 };
    let flavor = cursor.u32().map_err(|_| Error::NotSfnt)?;
    if !matches!(flavor, 0x0001_0000 | 0x4f54_544f | 0x7472_7565) {
        return Err(Error::NotSfnt);
    }
    let count = cursor.u16()?;
    cursor.at += 6;
    let mut tables = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let tag = cursor.tag()?;
        let _checksum = cursor.u32()?;
        let offset = cursor.u32()? as usize;
        let length = cursor.u32()? as usize;
        let body = offset.checked_add(length).and_then(|end| data.get(offset..end)).ok_or(Error::Truncated)?;
        tables.push((tag, body.to_vec()));
    }
    Ok(Sfnt { flavor, tables })
}

pub fn write(font: &Sfnt) -> Vec<u8> {
    let mut tables = font.tables.clone();
    tables.sort_by_key(|(tag, _)| *tag);
    if let Some((_, head)) = tables.iter_mut().find(|(tag, _)| tag == b"head") {
        head[HEAD_ADJUSTMENT].copy_from_slice(&[0; 4]);
    }
    let mut out = crate::assemble_sfnt(font.flavor, &tables);
    let adjustment = CHECKSUM_MAGIC.wrapping_sub(table_checksum(&out));
    if let Some(at) = head_offset(&out) {
        out[at + HEAD_ADJUSTMENT.start..at + HEAD_ADJUSTMENT.end].copy_from_slice(&adjustment.to_be_bytes());
    }
    out
}

fn head_offset(sfnt: &[u8]) -> Option<usize> {
    let count = u16::from_be_bytes([sfnt[4], sfnt[5]]) as usize;
    (0..count).map(|i| 12 + i * 16).find(|&record| &sfnt[record..record + 4] == b"head").map(|record| {
        u32::from_be_bytes([sfnt[record + 8], sfnt[record + 9], sfnt[record + 10], sfnt[record + 11]]) as usize
    })
}
