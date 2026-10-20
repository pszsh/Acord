use std::hint::black_box;

use super::{Draw, Fold, SETS};

pub(crate) const W: usize = 8;
pub(crate) const H: usize = 8;

pub(crate) const Z_ANGLES: [i32; 27] = [3, 6, 9, 14, 17, 20, 23, 26, 29, 32, 36, 39, 42, 45, 48, 51, 54, 58, 61, 64, 67, 70, 73, 76, 81, 84, 87];

pub(crate) type Kernel = fn(&mut [u8], usize, &[u8], usize, usize, usize, i32, usize, usize);

pub(crate) fn run(kernel: Kernel, angle: fn(&mut Draw) -> i32, calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut edges = vec![[0u8; 257]; SETS];
    let mut angles = [0i32; SETS];
    for (edge, a) in edges.iter_mut().zip(angles.iter_mut()) {
        for p in &mut edge[128 - H * 2..=128 + W * 2] {
            *p = (draw.next() % 256) as u8;
        }
        *a = angle(&mut draw);
    }
    let kernel = black_box(kernel);
    let mut dst = vec![[0u8; W * H]; SETS];
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut dst[s], W, &edges[s], 128, W, H, angles[s], W, H);
    }
    let mut fold = Fold::new();
    for block in &dst {
        for &v in block {
            fold.add(v as i32);
        }
    }
    fold.shown()
}

pub(crate) fn no_angle(_: &mut Draw) -> i32 {
    0
}

macro_rules! dc_gen_fn {
    () => {
        fn dc_gen(edges: &[u8], tl: usize, width: usize, height: usize) -> u32 {
            let mut dc = ((width + height) >> 1) as u32;
            for &p in &edges[tl + 1..][..width] {
                dc += p as u32;
            }
            for &p in &edges[tl - height..tl] {
                dc += p as u32;
            }
            dc >>= (width + height).trailing_zeros();
            if width != height {
                dc *= if width > height * 2 || height > width * 2 { 0x3334 } else { 0x5556 };
                dc >>= 16;
            }
            dc
        }
    };
}

pub(crate) use dc_gen_fn;

macro_rules! edge_filters {
    () => {
        #[inline(never)]
        fn get_filter_strength(wh: i32, angle: i32, is_sm: bool) -> i32 {
            if is_sm {
                if wh <= 8 {
                    if angle >= 64 {
                        return 2;
                    }
                    if angle >= 40 {
                        return 1;
                    }
                } else if wh <= 16 {
                    if angle >= 48 {
                        return 2;
                    }
                    if angle >= 20 {
                        return 1;
                    }
                } else if wh <= 24 {
                    if angle >= 4 {
                        return 3;
                    }
                } else {
                    return 3;
                }
            } else if wh <= 8 {
                if angle >= 56 {
                    return 1;
                }
            } else if wh <= 16 {
                if angle >= 40 {
                    return 1;
                }
            } else if wh <= 24 {
                if angle >= 32 {
                    return 3;
                }
                if angle >= 16 {
                    return 2;
                }
                if angle >= 8 {
                    return 1;
                }
            } else if wh <= 32 {
                if angle >= 32 {
                    return 3;
                }
                if angle >= 4 {
                    return 2;
                }
                return 1;
            } else {
                return 3;
            }
            0
        }

        fn at(input: &[u8], i: i32, from: i32) -> i32 {
            input[($crate::dav1d::iclip(i, from, from + input.len() as i32 - 1) - from) as usize] as i32
        }

        #[inline(never)]
        fn filter_edge(out: &mut [u8], sz: i32, lim_from: i32, lim_to: i32, input: &[u8], from: i32, strength: i32) {
            const KERNEL: [[i32; 5]; 3] = [[0, 4, 8, 4, 0], [0, 5, 6, 5, 0], [2, 4, 4, 4, 2]];
            assert!(strength > 0);
            let mut i = 0;
            while i < sz.min(lim_from) {
                out[i as usize] = at(input, i, from) as u8;
                i += 1;
            }
            while i < lim_to.min(sz) {
                let mut s = 0;
                for (j, &k) in KERNEL[(strength - 1) as usize].iter().enumerate() {
                    s += at(input, i - 2 + j as i32, from) * k;
                }
                out[i as usize] = ((s + 8) >> 4) as u8;
                i += 1;
            }
            while i < sz {
                out[i as usize] = at(input, i, from) as u8;
                i += 1;
            }
        }

        fn get_upsample(wh: i32, angle: i32, is_sm: bool) -> bool {
            angle < 40 && wh <= 16 >> is_sm as i32
        }

        #[inline(never)]
        fn upsample_edge(out: &mut [u8], hsz: i32, input: &[u8], from: i32) {
            const KERNEL: [i32; 4] = [-1, 9, 9, -1];
            let mut i = 0;
            while i < hsz - 1 {
                out[(i * 2) as usize] = at(input, i, from) as u8;
                let mut s = 0;
                for (j, &k) in KERNEL.iter().enumerate() {
                    s += at(input, i + j as i32 - 1, from) * k;
                }
                out[(i * 2 + 1) as usize] = $crate::dav1d::iclip_u8((s + 8) >> 4) as u8;
                i += 1;
            }
            out[(i * 2) as usize] = at(input, i, from) as u8;
        }
    };
}

pub(crate) use edge_filters;
