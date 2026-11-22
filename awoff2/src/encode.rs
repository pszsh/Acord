use std::io::Write;

use crate::sfnt::Sfnt;
use crate::{CUSTOM_TAG, HEADER_LEN, KNOWN_TAGS, SIGNATURE};

const NULL_GLYF_TRANSFORM: u8 = 3;
const BROTLI_QUALITY: u32 = 11;
const BROTLI_WINDOW: u32 = 22;

fn base128(mut value: u32, out: &mut Vec<u8>) {
    let mut groups = vec![(value & 0x7f) as u8];
    value >>= 7;
    while value > 0 {
        groups.push((value & 0x7f) as u8 | 0x80);
        value >>= 7;
    }
    out.extend(groups.into_iter().rev());
}

fn directory_entry(tag: &[u8; 4], length: usize, out: &mut Vec<u8>) {
    let transform = match tag {
        b"glyf" | b"loca" => NULL_GLYF_TRANSFORM,
        _ => 0,
    };
    match KNOWN_TAGS.iter().position(|known| *known == tag) {
        Some(index) => out.push(transform << 6 | index as u8),
        None => {
            out.push(transform << 6 | CUSTOM_TAG);
            out.extend_from_slice(tag);
        }
    }
    base128(length as u32, out);
}

pub fn encode(font: &Sfnt) -> Vec<u8> {
    let sfnt = crate::sfnt::write(font);
    let sorted = crate::sfnt::read(&sfnt).expect("an sfnt just written reads back");
    let mut directory = Vec::new();
    let mut stream = Vec::new();
    for (tag, data) in &sorted.tables {
        directory_entry(tag, data.len(), &mut directory);
        stream.extend_from_slice(data);
    }
    let mut compressor = brotli::CompressorWriter::new(Vec::new(), 4096, BROTLI_QUALITY, BROTLI_WINDOW);
    compressor.write_all(&stream).expect("brotli compresses in memory");
    let compressed = compressor.into_inner();

    let unpadded = HEADER_LEN + directory.len() + compressed.len();
    let length = (unpadded + 3) & !3;
    let mut out = Vec::with_capacity(length);
    out.extend_from_slice(SIGNATURE);
    out.extend_from_slice(&sorted.flavor.to_be_bytes());
    out.extend_from_slice(&(length as u32).to_be_bytes());
    out.extend_from_slice(&(sorted.tables.len() as u16).to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&(sfnt.len() as u32).to_be_bytes());
    out.extend_from_slice(&(compressed.len() as u32).to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.resize(HEADER_LEN, 0);
    out.extend_from_slice(&directory);
    out.extend_from_slice(&compressed);
    out.resize(length, 0);
    out
}
