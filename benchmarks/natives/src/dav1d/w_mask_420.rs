use std::hint::black_box;

use super::{iclip_u8, Draw, Fold, SETS};

const W: usize = 16;
const H: usize = 16;

#[allow(clippy::too_many_arguments)]
pub(crate) fn w_mask_420(dst: &mut [u8], dst_stride: usize, tmp1: &[i16], tmp2: &[i16], w: usize, h: usize, mask: &mut [u8], sign: i32) {
    let intermediate_bits = 4;
    let bitdepth = 8;
    let sh = intermediate_bits + 6;
    let rnd = 32 << intermediate_bits;
    let mask_sh = bitdepth + intermediate_bits - 4;
    let mask_rnd = 1 << (mask_sh - 5);
    let weight = |a: i16, b: i16| {
        let diff = a as i32 - b as i32;
        let m = (38 + ((diff.abs() + mask_rnd) >> mask_sh)).min(64);
        (m, iclip_u8((diff * m + b as i32 * 64 + rnd) >> sh) as u8)
    };
    let tmp1 = &tmp1[..w * h];
    let tmp2 = &tmp2[..w * h];
    let mut mask_at = 0;
    for (y, (tmp1, tmp2)) in tmp1.chunks_exact(w).zip(tmp2.chunks_exact(w)).enumerate() {
        let left = h - y;
        let dst = &mut dst[y * dst_stride..][..w];
        let mask = &mut mask[mask_at..][..w / 2];
        let pairs = dst.as_chunks_mut::<2>().0.iter_mut().zip(tmp1.as_chunks::<2>().0).zip(tmp2.as_chunks::<2>().0).zip(mask.iter_mut());
        for (((d, a), b), mk) in pairs {
            let (m, first) = weight(a[0], b[0]);
            let (n, second) = weight(a[1], b[1]);
            d[0] = first;
            d[1] = second;
            *mk = if left & 1 != 0 { ((m + n + *mk as i32 + 2 - sign) >> 2) as u8 } else { (m + n) as u8 };
        }
        if left & 1 != 0 {
            mask_at += w / 2;
        }
    }
}

type Kernel = fn(&mut [u8], usize, &[i16], &[i16], usize, usize, &mut [u8], i32);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut tmp1 = vec![[0i16; W * H]; SETS];
    let mut tmp2 = vec![[0i16; W * H]; SETS];
    let mut signs = [0i32; SETS];
    for s in 0..SETS {
        for i in 0..W * H {
            tmp1[s][i] = (draw.next() % 14345 - 5132) as i16;
            tmp2[s][i] = (draw.next() % 14345 - 5132) as i16;
        }
        signs[s] = draw.next() % 2;
    }
    let kernel = black_box(w_mask_420 as Kernel);
    let mut dst = vec![[0u8; W * H]; SETS];
    let mut masks = vec![[0u8; (W / 2) * (H / 2)]; SETS];
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut dst[s], W, &tmp1[s], &tmp2[s], W, H, &mut masks[s], signs[s]);
    }
    let mut fold = Fold::new();
    for (block, mask) in dst.iter().zip(&masks) {
        for &v in block {
            fold.add(v as i32);
        }
        for &v in mask {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
