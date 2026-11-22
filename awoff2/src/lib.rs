mod encode;
mod glyf;
pub mod sfnt;

pub use encode::encode;
pub use sfnt::Sfnt;

use std::io::Read;

const SIGNATURE: &[u8; 4] = b"wOF2";
const HEADER_LEN: usize = 48;
const MOST_DECODED: u64 = 30 * 1024 * 1024;
const CUSTOM_TAG: u8 = 63;

const KNOWN_TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post",
    b"cvt ", b"fpgm", b"glyf", b"loca", b"prep", b"CFF ", b"VORG", b"EBDT",
    b"EBLC", b"gasp", b"hdmx", b"kern", b"LTSH", b"PCLT", b"VDMX", b"vhea",
    b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC", b"JSTF", b"MATH",
    b"CBDT", b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar",
    b"bdat", b"bloc", b"bsln", b"cvar", b"fdsc", b"feat", b"fmtx", b"fvar",
    b"gvar", b"hsty", b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop",
    b"trak", b"Zapf", b"Silf", b"Glat", b"Gloc", b"Feat", b"Sill",
];

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    NotWoff2,
    Truncated,
    BadTableDirectory,
    Brotli,
    ShortPayload,
    LongPayload,
    TooLarge,
    BadGlyfStream,
    UnsupportedTransform(String),
    NotSfnt,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotWoff2 => write!(f, "not a WOFF2 font"),
            Error::Truncated => write!(f, "WOFF2 header is truncated"),
            Error::BadTableDirectory => write!(f, "WOFF2 table directory is malformed"),
            Error::Brotli => write!(f, "WOFF2 payload failed to decompress"),
            Error::ShortPayload => write!(f, "WOFF2 payload is shorter than its table directory"),
            Error::LongPayload => write!(f, "WOFF2 payload is longer than its table directory"),
            Error::TooLarge => write!(f, "WOFF2 font's tables add up to more than 30 MB"),
            Error::BadGlyfStream => write!(f, "WOFF2 glyf transform streams are malformed"),
            Error::UnsupportedTransform(tag) => {
                write!(f, "WOFF2 table '{}' uses a transform that is not decoded yet", tag)
            }
            Error::NotSfnt => write!(f, "not a TrueType or OpenType font"),
        }
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn u8(&mut self) -> Result<u8, Error> {
        let b = *self.bytes.get(self.at).ok_or(Error::Truncated)?;
        self.at += 1;
        Ok(b)
    }

    fn u16(&mut self) -> Result<u16, Error> {
        Ok(u16::from_be_bytes([self.u8()?, self.u8()?]))
    }

    fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_be_bytes([self.u8()?, self.u8()?, self.u8()?, self.u8()?]))
    }

    fn tag(&mut self) -> Result<[u8; 4], Error> {
        Ok([self.u8()?, self.u8()?, self.u8()?, self.u8()?])
    }

    fn base128(&mut self) -> Result<u32, Error> {
        let mut value: u32 = 0;
        for i in 0..5 {
            let byte = self.u8()?;
            if i == 0 && byte == 0x80 {
                return Err(Error::BadTableDirectory);
            }
            if value & 0xfe00_0000 != 0 {
                return Err(Error::BadTableDirectory);
            }
            value = (value << 7) | u32::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(Error::BadTableDirectory)
    }
}

struct TableEntry {
    tag: [u8; 4],
    transform: u8,
    payload_length: u32,
}

impl TableEntry {
    fn is_transformed(&self) -> bool {
        match &self.tag {
            b"glyf" | b"loca" => self.transform != 3,
            b"hmtx" => self.transform != 0,
            _ => self.transform != 0,
        }
    }
}

fn read_directory(cursor: &mut Cursor, count: u16) -> Result<Vec<TableEntry>, Error> {
    let mut tables = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let flags = cursor.u8()?;
        let index = flags & 0x3f;
        let transform = flags >> 6;
        let tag = if index == CUSTOM_TAG {
            cursor.tag()?
        } else {
            *KNOWN_TAGS[index as usize]
        };
        let orig_length = cursor.base128()?;
        let mut entry = TableEntry { tag, transform, payload_length: orig_length };
        if entry.is_transformed() {
            entry.payload_length = cursor.base128()?;
        }
        tables.push(entry);
    }
    Ok(tables)
}

fn table_checksum(data: &[u8]) -> u32 {
    let mut sum: u32 = 0;
    for chunk in data.chunks(4) {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum = sum.wrapping_add(u32::from_be_bytes(word));
    }
    sum
}

fn assemble_sfnt(flavor: u32, tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let count = tables.len() as u16;
    let entry_selector = (15u16 - count.max(1).leading_zeros() as u16).min(15);
    let search_range = (1u16 << entry_selector).saturating_mul(16);
    let range_shift = count.saturating_mul(16).saturating_sub(search_range);

    let body: usize = tables.iter().map(|(_, d)| (d.len() + 3) & !3).sum();
    let mut out = Vec::with_capacity(12 + tables.len() * 16 + body);

    out.extend_from_slice(&flavor.to_be_bytes());
    out.extend_from_slice(&count.to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&range_shift.to_be_bytes());

    let mut offset = 12 + tables.len() * 16;
    let mut records: Vec<u8> = Vec::with_capacity(tables.len() * 16);
    for (tag, data) in tables {
        records.extend_from_slice(tag);
        records.extend_from_slice(&table_checksum(data).to_be_bytes());
        records.extend_from_slice(&(offset as u32).to_be_bytes());
        records.extend_from_slice(&(data.len() as u32).to_be_bytes());
        offset += (data.len() + 3) & !3;
    }
    out.extend_from_slice(&records);

    for (_, data) in tables {
        out.extend_from_slice(data);
        out.resize((out.len() + 3) & !3, 0);
    }
    out
}

pub fn decode(data: &[u8]) -> Result<Vec<u8>, Error> {
    if data.len() < HEADER_LEN || &data[..4] != SIGNATURE {
        return Err(Error::NotWoff2);
    }
    let mut cursor = Cursor { bytes: data, at: 4 };
    let flavor = cursor.u32()?;
    let _length = cursor.u32()?;
    let num_tables = cursor.u16()?;
    let _reserved = cursor.u16()?;
    let _total_sfnt_size = cursor.u32()?;
    let _total_compressed_size = cursor.u32()?;
    let _major = cursor.u16()?;
    let _minor = cursor.u16()?;
    let _meta_offset = cursor.u32()?;
    let _meta_length = cursor.u32()?;
    let _meta_orig_length = cursor.u32()?;
    let _priv_offset = cursor.u32()?;
    let _priv_length = cursor.u32()?;

    let tables = read_directory(&mut cursor, num_tables)?;
    if let Some(t) = tables
        .iter()
        .find(|t| t.is_transformed() && !matches!(&t.tag, b"glyf" | b"loca"))
    {
        return Err(Error::UnsupportedTransform(
            String::from_utf8_lossy(&t.tag).trim_end().to_string(),
        ));
    }

    let declared: u64 = tables.iter().map(|t| u64::from(t.payload_length)).sum();
    if declared > MOST_DECODED {
        return Err(Error::TooLarge);
    }
    let compressed = data.get(cursor.at..).ok_or(Error::Truncated)?;
    let mut payload = Vec::new();
    brotli::Decompressor::new(compressed, 4096)
        .take(declared + 1)
        .read_to_end(&mut payload)
        .map_err(|_| Error::Brotli)?;
    if payload.len() as u64 > declared {
        return Err(Error::LongPayload);
    }

    let mut at = 0usize;
    let mut built: Vec<([u8; 4], Vec<u8>)> = Vec::with_capacity(tables.len());
    let mut rebuilt_loca: Option<Vec<u8>> = None;
    for entry in &tables {
        let end = at
            .checked_add(entry.payload_length as usize)
            .filter(|e| *e <= payload.len())
            .ok_or(Error::ShortPayload)?;
        let raw = &payload[at..end];
        at = end;

        if &entry.tag == b"glyf" && entry.is_transformed() {
            let rebuilt = glyf::reconstruct(raw)?;
            rebuilt_loca = Some(rebuilt.loca);
            built.push((entry.tag, rebuilt.glyf));
            continue;
        }
        if &entry.tag == b"loca" && entry.is_transformed() {
            let loca = rebuilt_loca.take().ok_or(Error::BadGlyfStream)?;
            built.push((entry.tag, loca));
            continue;
        }
        built.push((entry.tag, raw.to_vec()));
    }

    if rebuilt_loca.is_some() {
        return Err(Error::BadGlyfStream);
    }
    if tables.iter().any(|t| &t.tag == b"glyf" && t.is_transformed()) {
        set_long_loca(&mut built);
    }

    Ok(assemble_sfnt(flavor, &built))
}

fn set_long_loca(tables: &mut [([u8; 4], Vec<u8>)]) {
    for (tag, data) in tables.iter_mut() {
        if tag == b"head" && data.len() >= 52 {
            data[50..52].copy_from_slice(&1i16.to_be_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_anything_that_is_not_woff2() {
        assert_eq!(decode(b"not a font at all............................").unwrap_err(), Error::NotWoff2);
        assert_eq!(decode(b"wOF2").unwrap_err(), Error::NotWoff2);
    }

    #[test]
    fn base128_reads_multi_byte_lengths() {
        let mut c = Cursor { bytes: &[0x2a], at: 0 };
        assert_eq!(c.base128().unwrap(), 42);
        let mut c = Cursor { bytes: &[0x81, 0x00], at: 0 };
        assert_eq!(c.base128().unwrap(), 128);
    }

    #[test]
    fn base128_rejects_a_leading_pad_byte() {
        let mut c = Cursor { bytes: &[0x80, 0x01], at: 0 };
        assert_eq!(c.base128().unwrap_err(), Error::BadTableDirectory);
    }

    fn one_table_font(declared: u32, stream: &[u8]) -> Vec<u8> {
        let mut font = Vec::with_capacity(HEADER_LEN + 8);
        font.extend_from_slice(SIGNATURE);
        font.extend_from_slice(&0x4f54_544fu32.to_be_bytes());
        font.extend_from_slice(&0u32.to_be_bytes());
        font.extend_from_slice(&1u16.to_be_bytes());
        font.resize(HEADER_LEN, 0);
        font.push(13);
        let mut groups = vec![(declared & 0x7f) as u8];
        let mut rest = declared >> 7;
        while rest > 0 {
            groups.push((rest & 0x7f) as u8 | 0x80);
            rest >>= 7;
        }
        font.extend(groups.into_iter().rev());
        let mut compressed = brotli::CompressorWriter::new(Vec::new(), 4096, 1, 22);
        std::io::Write::write_all(&mut compressed, stream).expect("brotli compresses in memory");
        font.extend(compressed.into_inner());
        font
    }

    #[test]
    fn a_payload_is_decoded_up_to_what_its_directory_declares_and_no_further() {
        let fits = decode(&one_table_font(8, &[7; 8])).map(|sfnt| sfnt.len());
        let longer = decode(&one_table_font(8, &[7; 9])).map(|sfnt| sfnt.len());
        let most = 30 * 1024 * 1024;
        let bomb = decode(&one_table_font(most + 1, &vec![0; most as usize + 1])).map(|sfnt| sfnt.len());
        assert_eq!([fits, longer, bomb], [Ok(36), Err(Error::LongPayload), Err(Error::TooLarge)]);
    }

    #[test]
    fn the_known_tag_table_is_the_spec_length() {
        assert_eq!(KNOWN_TAGS.len(), 63);
        assert_eq!(KNOWN_TAGS[13], b"CFF ");
        assert_eq!(KNOWN_TAGS[10], b"glyf");
    }

    #[test]
    fn an_assembled_font_carries_aligned_offsets() {
        let tables = vec![(*b"CFF ", vec![1u8, 2, 3]), (*b"head", vec![9u8; 5])];
        let sfnt = assemble_sfnt(0x4f54_544f, &tables);
        assert_eq!(&sfnt[..4], b"OTTO");
        assert_eq!(u16::from_be_bytes([sfnt[4], sfnt[5]]), 2);
        let first_offset = u32::from_be_bytes([sfnt[20], sfnt[21], sfnt[22], sfnt[23]]);
        assert_eq!(first_offset, 12 + 32);
        assert_eq!(first_offset % 4, 0);
        let second_offset = u32::from_be_bytes([sfnt[36], sfnt[37], sfnt[38], sfnt[39]]);
        assert_eq!(second_offset % 4, 0);
    }
}
