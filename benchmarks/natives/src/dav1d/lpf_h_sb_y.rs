use std::hint::black_box;

use super::lpf::{self, init_lpf_border, init_lut, Av1FilterLut};
use super::{Draw, Fold, SETS};

const LPF_BLKS: usize = 32;
const LPF_W: usize = 16;
const LPF_H: usize = LPF_BLKS * 4;

lpf::loop_filter_fn!();

#[allow(clippy::too_many_arguments)]
pub(crate) fn loop_filter_h_sb128y(
    dst: &mut [u8],
    at: usize,
    stride: usize,
    vmask: &[u32; 4],
    l: &[[u8; 4]],
    l_at: usize,
    b4_stride: usize,
    lut: &Av1FilterLut,
    _h: usize,
) {
    let vm = vmask[0] | vmask[1] | vmask[2];
    let (mut at, mut l_at) = (at, l_at);
    let mut y: u32 = 1;
    while vm & !y.wrapping_sub(1) != 0 {
        if vm & y != 0 {
            let level = match l[l_at][0] {
                0 => l[l_at - 1][0],
                level => level,
            } as usize;
            if level != 0 {
                let h = (level >> 4) as i32;
                let (e, i) = (lut.e[level] as i32, lut.i[level] as i32);
                match (vmask[2] & y != 0, vmask[1] & y != 0) {
                    (true, _) => loop_filter::<16>(dst, at, e, i, h, stride, 1),
                    (false, true) => loop_filter::<8>(dst, at, e, i, h, stride, 1),
                    (false, false) => loop_filter::<4>(dst, at, e, i, h, stride, 1),
                }
            }
        }
        y <<= 1;
        at += 4 * stride;
        l_at += b4_stride;
    }
}

type Kernel = fn(&mut [u8], usize, usize, &[u32; 4], &[[u8; 4]], usize, usize, &Av1FilterLut, usize);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut blocks = vec![[0u8; LPF_H * LPF_W]; SETS];
    let mut vmasks = [[0u32; 4]; SETS];
    let mut levels = vec![[[0u8; 4]; LPF_BLKS * 2]; SETS];
    let mut luts = Vec::with_capacity(SETS);
    for ((block, vmask), l) in blocks.iter_mut().zip(vmasks.iter_mut()).zip(levels.iter_mut()) {
        let lut = init_lut(&mut draw);
        for j in 0..LPF_BLKS {
            let idx = draw.next() % 4;
            if idx != 0 {
                vmask[idx as usize - 1] |= 1 << j;
            }
            l[j * 2][0] = (draw.next() & 63) as u8;
            l[j * 2 + 1][0] = (draw.next() & 63) as u8;
        }
        for i in 0..4 * LPF_BLKS {
            let x = i >> 2;
            let level = match l[2 * x + 1][0] {
                0 => l[2 * x][0],
                level => level,
            } as usize;
            init_lpf_border(block, 8 + i * LPF_W, 1, lut.e[level] as i32, lut.i[level] as i32, 0xff, &mut draw);
        }
        luts.push(lut);
    }
    let kernel = black_box(loop_filter_h_sb128y as Kernel);
    let mut filtered = vec![[0u8; LPF_H * LPF_W]; SETS];
    for c in 0..calls {
        let s = c % SETS;
        filtered[s].copy_from_slice(&blocks[s]);
        kernel(&mut filtered[s], 8, LPF_W, &vmasks[s], &levels[s], 1, 2, &luts[s], LPF_BLKS);
    }
    let mut fold = Fold::new();
    for block in &filtered {
        for &v in block {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
