const MODE_MASK: u32 = 0x0f00_0000;
const MODE_FRAMELESS: u32 = 0x0200_0000;
const MODE_DWARF: u32 = 0x0300_0000;
const MODE_FRAME: u32 = 0x0400_0000;
const STACK_SIZE_MASK: u32 = 0x00ff_f000;
const X_PAIRS: [(u32, u8, u8); 5] = [(0x1, 19, 20), (0x2, 21, 22), (0x4, 23, 24), (0x8, 25, 26), (0x10, 27, 28)];
const D_PAIRS: [(u32, u8, u8); 4] = [(0x100, 72, 73), (0x200, 74, 75), (0x400, 76, 77), (0x800, 78, 79)];
const DW_CFA_DEF_CFA: u8 = 0x0c;
const DW_CFA_DEF_CFA_OFFSET: u8 = 0x0e;
const DW_CFA_OFFSET: u8 = 0x80;
const DW_CFA_OFFSET_EXTENDED: u8 = 0x05;
const SP: u8 = 31;
const FP: u8 = 29;
const LR: u8 = 30;

pub struct Rules {
    pub code_align: u64,
    pub data_align: i64,
    pub return_register: u64,
    pub initial: Vec<u8>,
    pub instructions: Vec<u8>,
}

pub struct Entry<'r> {
    pub start: usize,
    pub length: u64,
    pub personality: usize,
    pub lsda: Option<usize>,
    pub rules: &'r Rules,
}

pub fn uleb(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        match value {
            0 => return out.push(byte),
            _ => out.push(byte | 0x80),
        }
    }
}

fn sleb(out: &mut Vec<u8>, mut value: i64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        let done = (value == 0 && byte & 0x40 == 0) || (value == -1 && byte & 0x40 != 0);
        match done {
            true => return out.push(byte),
            false => out.push(byte | 0x80),
        }
    }
}

fn padded(record: &mut Vec<u8>) {
    while record.len() % 8 != 0 {
        record.push(0);
    }
}

fn sized(mut body: Vec<u8>) -> Vec<u8> {
    let mut record = vec![0; 4];
    record.append(&mut body);
    padded(&mut record);
    let length = (record.len() - 4) as u32;
    record[0..4].copy_from_slice(&length.to_le_bytes());
    record
}

fn common(entry: &Entry) -> Vec<u8> {
    let mut body = vec![0, 0, 0, 0, 1];
    let augmentation: &[u8] = match (entry.personality != 0, entry.lsda.is_some()) {
        (true, true) => b"zPLR\0",
        (true, false) => b"zPR\0",
        (false, true) => b"zLR\0",
        (false, false) => b"zR\0",
    };
    body.extend_from_slice(augmentation);
    uleb(&mut body, entry.rules.code_align);
    sleb(&mut body, entry.rules.data_align);
    uleb(&mut body, entry.rules.return_register);
    let mut data = Vec::new();
    if entry.personality != 0 {
        data.push(0x00);
        data.extend_from_slice(&(entry.personality as u64).to_le_bytes());
    }
    if entry.lsda.is_some() {
        data.push(0x00);
    }
    data.push(0x00);
    uleb(&mut body, data.len() as u64);
    body.append(&mut data);
    body.extend_from_slice(&entry.rules.initial);
    sized(body)
}

fn saved(rules: &mut Vec<u8>, register: u8, slot: u8) {
    match register < 64 {
        true => rules.extend_from_slice(&[DW_CFA_OFFSET | register, slot]),
        false => rules.extend_from_slice(&[DW_CFA_OFFSET_EXTENDED, register, slot]),
    }
}

pub fn compact(encoding: u32) -> Option<Rules> {
    let mut instructions = Vec::new();
    match encoding & MODE_MASK {
        MODE_FRAMELESS => {
            instructions.push(DW_CFA_DEF_CFA_OFFSET);
            uleb(&mut instructions, (((encoding & STACK_SIZE_MASK) >> 12) * 16) as u64);
        }
        MODE_FRAME => {
            instructions.extend_from_slice(&[DW_CFA_DEF_CFA, FP, 16]);
            saved(&mut instructions, LR, 1);
            saved(&mut instructions, FP, 2);
            let mut slot = 3;
            for (bit, first, second) in X_PAIRS.iter().chain(D_PAIRS.iter()) {
                if encoding & bit != 0 {
                    saved(&mut instructions, *first, slot);
                    saved(&mut instructions, *second, slot + 1);
                    slot += 2;
                }
            }
        }
        _ => return None,
    }
    Some(Rules { code_align: 1, data_align: -8, return_register: LR as u64, initial: vec![DW_CFA_DEF_CFA, SP, 0], instructions })
}

pub fn is_dwarf(encoding: u32) -> bool {
    encoding & MODE_MASK == MODE_DWARF
}

pub fn records(entry: &Entry) -> (Vec<u8>, usize) {
    let mut records = common(entry);
    let fde_at = records.len();
    let mut body = Vec::new();
    body.extend_from_slice(&((fde_at + 4) as u32).to_le_bytes());
    body.extend_from_slice(&(entry.start as u64).to_le_bytes());
    body.extend_from_slice(&entry.length.to_le_bytes());
    match entry.lsda {
        Some(lsda) => {
            uleb(&mut body, 8);
            body.extend_from_slice(&(lsda as u64).to_le_bytes());
        }
        None => uleb(&mut body, 0),
    }
    body.extend_from_slice(&entry.rules.instructions);
    let mut fde = sized(body);
    records.append(&mut fde);
    padded(&mut records);
    (records, fde_at)
}

unsafe extern "C" {
    fn __register_frame(fde: *const u8);
}

pub fn registered(fde: usize) {
    unsafe { __register_frame(fde as *const u8) };
}

pub struct Reader<'b> {
    pub bytes: &'b [u8],
    pub at: usize,
}

impl Reader<'_> {
    pub fn byte(&mut self) -> Result<u8, String> {
        let byte = *self.bytes.get(self.at).ok_or("an unwind record ends early")?;
        self.at += 1;
        Ok(byte)
    }

    pub fn uleb(&mut self) -> Result<u64, String> {
        let (mut value, mut shift) = (0u64, 0);
        loop {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7f) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
    }

    pub fn sleb(&mut self) -> Result<i64, String> {
        let (mut value, mut shift) = (0i64, 0);
        loop {
            let byte = self.byte()?;
            value |= i64::from(byte & 0x7f) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                if shift < 64 && byte & 0x40 != 0 {
                    value |= -1 << shift;
                }
                return Ok(value);
            }
        }
    }

    pub fn u32(&mut self) -> Result<u32, String> {
        let bytes = self.bytes.get(self.at..self.at + 4).ok_or("an unwind record ends early")?;
        self.at += 4;
        Ok(u32::from_le_bytes(bytes.try_into().expect("four bytes")))
    }

    pub fn skip(&mut self, count: usize) {
        self.at += count;
    }
}

pub fn pointer_size(encoding: u8) -> Result<usize, String> {
    match encoding & 0x0f {
        0x00 | 0x04 | 0x0c => Ok(8),
        0x03 | 0x0b => Ok(4),
        0x02 | 0x0a => Ok(2),
        other => Err(format!("an unwind record encodes a pointer as {other:#x}, which the placer does not read")),
    }
}
