use super::{Draw, Fold};

pub(crate) const N_BS_SIZES: i32 = 22;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Mv(u32);

impl Mv {
    pub(crate) fn new(y: i16, x: i16) -> Self {
        Mv(y as u16 as u32 | (x as u16 as u32) << 16)
    }

    pub(crate) fn y(self) -> i16 {
        self.0 as i16
    }

    pub(crate) fn x(self) -> i16 {
        (self.0 >> 16) as i16
    }
}

pub(crate) const INVALID_MV: Mv = Mv(0x80008000);

#[derive(Clone, Copy, Default)]
#[repr(C, packed)]
pub(crate) struct TemporalBlock {
    pub(crate) mv: Mv,
    pub(crate) r#ref: u8,
}

#[derive(Clone, Copy, Default)]
#[repr(C, align(4))]
pub(crate) struct RefmvsBlock {
    pub(crate) mv: [Mv; 2],
    pub(crate) r#ref: [i8; 2],
    pub(crate) bs: u8,
    pub(crate) mf: u8,
}

pub(crate) fn gen_mv(draw: &mut Draw, total_bits: i32, mut spel_bits: i32) -> i32 {
    let mut bits = draw.next() & ((1 << spel_bits) - 1);
    loop {
        bits |= (draw.next() & 1) << spel_bits;
        if draw.next() & 1 == 0 {
            break;
        }
        spel_bits += 1;
        if spel_bits >= total_bits {
            break;
        }
    }
    if draw.next() & 1 != 0 { -bits } else { bits }
}

pub(crate) fn fold_temporal(fold: &mut Fold, rb: &TemporalBlock) {
    let mv = rb.mv;
    fold.add(mv.y() as i32);
    fold.add(mv.x() as i32);
    fold.add(rb.r#ref as i32);
}
