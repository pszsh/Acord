use std::hint::black_box;

use super::cdef::apply_sign;
use super::refmvs::{fold_temporal, Mv, TemporalBlock, INVALID_MV};
use super::{iclip, Draw, Fold, SETS};

const IW8: usize = 240;
const IH8: usize = 63;
const ROWS: usize = 16;
const N_MFMVS: usize = 3;
const INVALID_REF2CUR: i32 = -32;

pub(crate) struct RefmvsFrame<'a> {
    iw8: i32,
    ih8: i32,
    mfmv_ref: [u8; 3],
    mfmv_ref2cur: [i8; 3],
    mfmv_ref2ref: [[u8; 7]; 3],
    n_mfmvs: usize,
    rp_ref: [&'a [TemporalBlock]; 7],
    rp_stride: usize,
    n_tile_threads: i32,
}

fn projection_frac(num: i32, den: i32) -> i32 {
    const DIV_MULT: [u16; 32] = [
        0, 16384, 8192, 5461, 4096, 3276, 2730, 2340, 2048, 1820, 1638, 1489, 1365, 1260, 1170, 1092, 1024, 963, 910, 862, 819, 780, 744, 712,
        682, 655, 630, 606, 585, 564, 546, 528,
    ];
    assert!(den > 0 && den < 32);
    assert!(num > -32 && num < 32);
    num * DIV_MULT[den as usize] as i32
}

fn projected(v: i16, frac: i32) -> i32 {
    let p = v as i32 * frac;
    iclip((p + 8192 + (p >> 31)) >> 14, -0x3fff, 0x3fff)
}

fn moved(at: usize, offset: i32, ref_sign: i32) -> i32 {
    at as i32 + apply_sign(offset.abs() >> 6, offset ^ ref_sign)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn load_tmvs(rf: &RefmvsFrame, rp_proj: &mut [TemporalBlock], tile_row_idx: usize, col_start8: i32, col_end8: i32, row_start8: i32, row_end8: i32) {
    let tile_row_idx = if rf.n_tile_threads == 1 { 0 } else { tile_row_idx };
    assert!(row_start8 >= 0);
    assert!((row_end8 - row_start8) as u32 <= 16);
    let row_end8 = row_end8.min(rf.ih8);
    let col_start8i = (col_start8 - 8).max(0) as usize;
    let col_end8i = (col_end8 + 8).min(rf.iw8) as usize;
    let stride = rf.rp_stride;
    let proj = &mut rp_proj[16 * stride * tile_row_idx..];
    for k in 0..(row_end8 - row_start8).max(0) as usize {
        let row = &mut proj[((row_start8 & 15) as usize + k) * stride..];
        for x in col_start8..col_end8 {
            row[x as usize].mv = INVALID_MV;
        }
    }
    for n in 0..rf.n_mfmvs {
        let ref2cur = rf.mfmv_ref2cur[n] as i32;
        if ref2cur == INVALID_REF2CUR {
            continue;
        }
        let r#ref = rf.mfmv_ref[n] as i32;
        let ref_sign = r#ref - 4;
        let ref2refs = &rf.mfmv_ref2ref[n];
        let refs = &rf.rp_ref[r#ref as usize][row_start8 as usize * stride..];
        for (k, y) in (row_start8..row_end8).enumerate() {
            let r = &refs[k * stride..][..col_end8i];
            let y_sb_align = y & !7;
            let y_proj_start = y_sb_align.max(row_start8);
            let y_proj_end = (y_sb_align + 8).min(row_end8);
            let mut x = col_start8i;
            while x < col_end8i {
                let b = r[x];
                let b_ref = b.r#ref;
                if b_ref == 0 {
                    x += 1;
                    continue;
                }
                let ref2ref = ref2refs[(b_ref - 1) as usize] as i32;
                if ref2ref == 0 {
                    x += 1;
                    continue;
                }
                let b_mv = b.mv;
                let same = |t: TemporalBlock| t.r#ref == b_ref && { t.mv } == b_mv;
                let frac = projection_frac(ref2cur, ref2ref);
                let pos_y = moved(y as usize, projected(b_mv.y(), frac), ref_sign);
                if pos_y >= y_proj_start && pos_y < y_proj_end {
                    let mut pos_x = moved(x, projected(b_mv.x(), frac), ref_sign);
                    let row = &mut proj[(pos_y & 15) as usize * stride..][..col_end8 as usize];
                    loop {
                        let x_sb_align = (x & !7) as i32;
                        if pos_x >= (x_sb_align - 8).max(col_start8) && pos_x < (x_sb_align + 16).min(col_end8) {
                            row[pos_x as usize] = TemporalBlock { mv: b_mv, r#ref: ref2ref as u8 };
                        }
                        x += 1;
                        if x >= col_end8i || !same(r[x]) {
                            break;
                        }
                        pos_x += 1;
                    }
                } else {
                    x += 1;
                    while x < col_end8i && same(r[x]) {
                        x += 1;
                    }
                }
            }
        }
    }
}

fn get_min_mv_val(idx: i32) -> i32 {
    if idx <= 9 {
        idx
    } else if idx <= 18 {
        (idx - 9) * 10
    } else if idx <= 27 {
        (idx - 18) * 100
    } else if idx <= 36 {
        (idx - 27) * 1000
    } else {
        (idx - 36) * 10000
    }
}

fn wide_draw(draw: &mut Draw) -> i32 {
    let high = draw.next() % 32768;
    high * 32768 + draw.next() % 32768
}

fn component(draw: &mut Draw, probs: &[i32; 32], prob: i32, ref2ref: i32) -> Option<i16> {
    let mut acc = 0;
    for (i, &p) in probs.iter().enumerate() {
        acc += p;
        if prob < acc {
            let min = get_min_mv_val(i as i32);
            let max = get_min_mv_val(i as i32 + 1);
            let val = min + draw.next() % (max - min);
            return Some(iclip(val * ref2ref, -(1 << 15), (1 << 15) - 1) as i16);
        }
    }
    None
}

fn gen_tmv(draw: &mut Draw, ref2ref: &[u8; 7]) -> TemporalBlock {
    const X_PROB: [i32; 32] = [
        26447556, 6800591, 3708783, 2198592, 1635940, 1145901, 1052602, 1261759, 1099739, 755108, 6075404, 4355916, 3254908, 2897157, 2273676,
        2154432, 1937436, 1694818, 1466863, 10203087, 5241546, 3328819, 2187483, 1458997, 1030842, 806863, 587219, 525024, 1858953, 422368, 114626,
        16992,
    ];
    const Y_PROB: [i32; 32] = [
        33845001, 7591218, 6425971, 4115838, 4032161, 2515962, 2614601, 2343656, 2898897, 1397254, 10125350, 5124449, 3232914, 2185499, 1608775,
        1342585, 980208, 795714, 649665, 3369250, 1298716, 486002, 279588, 235990, 110318, 89372, 66895, 46980, 153322, 32960, 4500, 389,
    ];
    let mut rb = TemporalBlock { r#ref: (draw.next() % 7) as u8, ..Default::default() };
    if rb.r#ref == 0 {
        return rb;
    }
    let scale = ref2ref[rb.r#ref as usize] as i32;
    let prob = wide_draw(draw) % 100000000;
    let x = component(draw, &X_PROB, prob, scale).unwrap_or(0);
    let y = component(draw, &Y_PROB, prob, scale).unwrap_or(0);
    rb.mv = Mv::new(y, x);
    rb
}

fn get_ref2cur(draw: &mut Draw) -> i32 {
    const REF2CUR: [i32; 11] = [35, 55, 67, 73, 78, 83, 84, 87, 90, 93, 100];
    let prob = draw.next() % 100;
    for (i, &limit) in REF2CUR.iter().enumerate() {
        if prob < limit {
            let k = i as i32 + 1;
            return if draw.next() & 1 != 0 { -k } else { k };
        }
    }
    0
}

fn get_seqlen(draw: &mut Draw) -> usize {
    let prob = draw.next() % 100000;
    let (len, max_len) = match prob {
        p if p < 25000 => (1, 0),
        p if p < 63000 => (2, 0),
        p if p < 65500 => (3, 0),
        p if p < 84500 => (4, 0),
        p if p < 88000 => (0, 7),
        p if p < 93500 => (8, 0),
        p if p < 95500 => (0, 15),
        p if p < 97370 => (16, 0),
        p if p < 98230 => (0, 31),
        p if p < 98630 => (32, 0),
        p if p < 98810 => (0, 47),
        p if p < 99010 => (48, 0),
        p if p < 99077 => (0, 63),
        p if p < 99242 => (64, 0),
        p if p < 99720 => (0, 239),
        _ => (240, 0),
    };
    if len != 0 { len } else { (1 + draw.next() % max_len) as usize }
}

struct Setup {
    mfmv_ref: [u8; 3],
    slots: [usize; 7],
}

type Kernel = fn(&RefmvsFrame, &mut [TemporalBlock], usize, i32, i32, i32, i32);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut refs = vec![[[TemporalBlock::default(); ROWS * IW8]; N_MFMVS]; SETS];
    let mut setups = Vec::with_capacity(SETS);
    for set in refs.iter_mut() {
        let mut mfmv_ref = [0u8; 3];
        let mut ref2ref = [[0u8; 7]; 3];
        for n in 0..N_MFMVS {
            mfmv_ref[n] = (draw.next() % 7) as u8;
            get_ref2cur(&mut draw);
            for r in ref2ref[n].iter_mut() {
                *r = (draw.next() & 31) as u8;
            }
        }
        let mut slots = [usize::MAX; 7];
        for (n, &r) in mfmv_ref.iter().enumerate() {
            if slots[r as usize] == usize::MAX {
                slots[r as usize] = n;
            }
        }
        for n in 0..N_MFMVS {
            let rp_ref = &mut set[slots[mfmv_ref[n] as usize]];
            for i in 0..ROWS {
                let mut j = 0;
                while j < IW8 {
                    let rb = gen_tmv(&mut draw, &ref2ref[n]);
                    let mut k = get_seqlen(&mut draw);
                    while k != 0 && j < IW8 {
                        rp_ref[i * IW8 + j] = rb;
                        k -= 1;
                        j += 1;
                    }
                }
            }
        }
        setups.push(Setup { mfmv_ref, slots });
    }
    let empty: &[TemporalBlock] = &[];
    let frames: Vec<RefmvsFrame> = refs
        .iter()
        .zip(&setups)
        .map(|(set, setup)| {
            let mut rp_ref = [empty; 7];
            for (r, &slot) in setup.slots.iter().enumerate() {
                if slot != usize::MAX {
                    rp_ref[r] = &set[slot];
                }
            }
            RefmvsFrame {
                iw8: IW8 as i32,
                ih8: IH8 as i32,
                mfmv_ref: setup.mfmv_ref,
                mfmv_ref2cur: [1; 3],
                mfmv_ref2ref: [[1; 7]; 3],
                n_mfmvs: N_MFMVS,
                rp_ref,
                rp_stride: IW8,
                n_tile_threads: 1,
            }
        })
        .collect();
    let kernel = black_box(load_tmvs as Kernel);
    let mut projected = vec![[TemporalBlock::default(); ROWS * IW8]; SETS];
    for c in 0..calls {
        let s = c % SETS;
        kernel(&frames[s], &mut projected[s], 0, 0, IW8 as i32, 0, ROWS as i32);
    }
    let mut fold = Fold::new();
    for set in &projected {
        for rb in set {
            fold_temporal(&mut fold, rb);
        }
    }
    fold.shown()
}
