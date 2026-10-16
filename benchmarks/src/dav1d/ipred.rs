use std::hint::black_box;

use super::{Draw, Fold, SETS};

pub(crate) const W: usize = 8;
pub(crate) const H: usize = 8;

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
