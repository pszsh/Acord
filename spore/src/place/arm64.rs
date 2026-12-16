pub const ISLAND: usize = 16;

pub fn branch(from: usize, to: usize) -> Option<u32> {
    let delta = to as i64 - from as i64;
    match (-(1 << 27)..(1 << 27)).contains(&delta) {
        true => Some(0x1400_0000 | ((delta >> 2) as u32 & 0x03ff_ffff)),
        false => None,
    }
}

pub fn branch_patched(instruction: u32, from: usize, to: usize) -> Option<u32> {
    let delta = to as i64 - from as i64;
    match (-(1 << 27)..(1 << 27)).contains(&delta) {
        true => Some((instruction & 0xfc00_0000) | ((delta >> 2) as u32 & 0x03ff_ffff)),
        false => None,
    }
}

pub fn island(to: usize) -> [u8; ISLAND] {
    let mut bytes = [0; ISLAND];
    bytes[0..4].copy_from_slice(&0x5800_0050u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&0xd61f_0200u32.to_le_bytes());
    bytes[8..16].copy_from_slice(&(to as u64).to_le_bytes());
    bytes
}

pub fn page_patched(instruction: u32, from: usize, to: usize) -> Option<u32> {
    let pages = ((to & !0xfff) as i64 - (from & !0xfff) as i64) >> 12;
    match (-(1 << 20)..(1 << 20)).contains(&pages) {
        true => {
            let pages = pages as u32;
            Some((instruction & 0x9f00_001f) | ((pages & 3) << 29) | (((pages >> 2) & 0x7ffff) << 5))
        }
        false => None,
    }
}

fn load_store_scale(instruction: u32) -> u32 {
    if instruction & 0x3b00_0000 != 0x3900_0000 {
        return 0;
    }
    match instruction & 0x0480_0000 == 0x0480_0000 {
        true => 4,
        false => instruction >> 30,
    }
}

pub fn page_offset_patched(instruction: u32, to: usize) -> Option<u32> {
    let scale = load_store_scale(instruction);
    let offset = (to & 0xfff) as u32;
    match offset & ((1 << scale) - 1) {
        0 => Some((instruction & !(0xfff << 10)) | (((offset >> scale) & 0xfff) << 10)),
        _ => None,
    }
}
