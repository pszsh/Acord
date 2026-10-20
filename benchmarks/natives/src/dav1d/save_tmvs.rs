use std::hint::black_box;

use super::refmvs::{fold_temporal, gen_mv, Mv, RefmvsBlock, TemporalBlock, N_BS_SIZES};
use super::tables::BLOCK_DIMENSIONS;
use super::{Draw, Fold, SETS};

const COLS: usize = 128;
const ROWS: usize = 16;

fn block_width8(bs: u8) -> usize {
    ((BLOCK_DIMENSIONS[bs as usize][0] + 1) >> 1) as usize
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn save_tmvs(
    rp: &mut [TemporalBlock],
    stride: usize,
    rr: &[&[RefmvsBlock]],
    ref_sign: &[u8; 7],
    col_end8: usize,
    row_end8: usize,
    col_start8: usize,
    row_start8: usize,
) {
    for y in row_start8..row_end8 {
        let b = &rr[(y & 15) * 2][..col_end8 * 2];
        let rp = &mut rp[(y - row_start8) * stride..];
        let mut x = col_start8;
        while x < col_end8 {
            let cand_b = &b[x * 2 + 1];
            let bw8 = block_width8(cand_b.bs);
            let usable = |k: usize| {
                let r = cand_b.r#ref[k];
                let mv = cand_b.mv[k];
                r > 0 && ref_sign[(r - 1) as usize] != 0 && ((mv.y() as i32).abs() | (mv.x() as i32).abs()) < 4096
            };
            let tmv = if usable(1) {
                TemporalBlock { mv: cand_b.mv[1], r#ref: cand_b.r#ref[1] as u8 }
            } else if usable(0) {
                TemporalBlock { mv: cand_b.mv[0], r#ref: cand_b.r#ref[0] as u8 }
            } else {
                TemporalBlock::default()
            };
            rp[x..][..bw8].fill(tmv);
            x += bw8;
        }
    }
}

type Kernel = fn(&mut [TemporalBlock], usize, &[&[RefmvsBlock]], &[u8; 7], usize, usize, usize, usize);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut blocks = vec![[[RefmvsBlock::default(); COLS * 2]; ROWS]; SETS];
    let mut ref_signs = [[0u8; 7]; SETS];
    for (set, ref_sign) in blocks.iter_mut().zip(ref_signs.iter_mut()) {
        for r in ref_sign.iter_mut() {
            *r = (draw.next() & 1) as u8;
        }
        for row in set.iter_mut() {
            let mut j = 0;
            while j < COLS {
                let mut bs = draw.next() % N_BS_SIZES;
                while j + block_width8(bs as u8) > COLS {
                    bs += 1;
                }
                let b = &mut row[j * 2 + 1];
                let first_x = gen_mv(&mut draw, 14, 10) as i16;
                let first_y = gen_mv(&mut draw, 14, 10) as i16;
                let second_x = gen_mv(&mut draw, 14, 10) as i16;
                let second_y = gen_mv(&mut draw, 14, 10) as i16;
                b.mv = [Mv::new(first_y, first_x), Mv::new(second_y, second_x)];
                b.r#ref[0] = (draw.next() % 9 - 1) as i8;
                b.r#ref[1] = (draw.next() % 9 - 1) as i8;
                b.bs = bs as u8;
                j += block_width8(bs as u8);
            }
        }
    }
    let empty: &[RefmvsBlock] = &[];
    let rows: Vec<[&[RefmvsBlock]; 31]> = blocks
        .iter()
        .map(|set| {
            let mut rr = [empty; 31];
            for (i, row) in set.iter().enumerate() {
                rr[i * 2] = row;
            }
            rr
        })
        .collect();
    let kernel = black_box(save_tmvs as Kernel);
    let mut saved = vec![[TemporalBlock::default(); ROWS * COLS]; SETS];
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut saved[s], COLS, &rows[s], &ref_signs[s], COLS, ROWS, 0, 0);
    }
    let mut fold = Fold::new();
    for set in &saved {
        for rb in set {
            fold_temporal(&mut fold, rb);
        }
    }
    fold.shown()
}
