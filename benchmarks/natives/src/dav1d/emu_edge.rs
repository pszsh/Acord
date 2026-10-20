use std::hint::black_box;

use super::{iclip, Draw, Fold, SETS};

const BW: usize = 23;
const BH: usize = 23;
const DST_STRIDE: usize = 32;
const HAVE_TOP: i32 = 1;
const HAVE_BOTTOM: i32 = 2;
const HAVE_LEFT: i32 = 4;
const HAVE_RIGHT: i32 = 8;

#[allow(clippy::too_many_arguments)]
pub(crate) fn emu_edge(
    bw: usize,
    bh: usize,
    iw: isize,
    ih: isize,
    x: isize,
    y: isize,
    dst: &mut [u8],
    dst_stride: usize,
    image: &[u8],
    image_stride: usize,
) {
    let at = iclip(y as i32, 0, ih as i32 - 1) as usize * image_stride + iclip(x as i32, 0, iw as i32 - 1) as usize;
    let left_ext = iclip(-x as i32, 0, bw as i32 - 1) as usize;
    let right_ext = iclip((x + bw as isize - iw) as i32, 0, bw as i32 - 1) as usize;
    assert!(left_ext + right_ext < bw);
    let top_ext = iclip(-y as i32, 0, bh as i32 - 1) as usize;
    let bottom_ext = iclip((y + bh as isize - ih) as i32, 0, bh as i32 - 1) as usize;
    assert!(top_ext + bottom_ext < bh);
    let center_w = bw - left_ext - right_ext;
    let center_h = bh - top_ext - bottom_ext;
    for row in 0..center_h {
        let blk = &mut dst[(top_ext + row) * dst_stride..][..bw];
        blk[left_ext..left_ext + center_w].copy_from_slice(&image[at + row * image_stride..][..center_w]);
        if left_ext > 0 {
            let edge = blk[left_ext];
            blk[..left_ext].fill(edge);
        }
        if right_ext > 0 {
            let edge = blk[left_ext + center_w - 1];
            blk[left_ext + center_w..].fill(edge);
        }
    }
    for row in 0..top_ext {
        let (above, from) = dst.split_at_mut(top_ext * dst_stride);
        above[row * dst_stride..][..bw].copy_from_slice(&from[..bw]);
    }
    for row in top_ext + center_h..top_ext + center_h + bottom_ext {
        let (above, here) = dst.split_at_mut(row * dst_stride);
        here[..bw].copy_from_slice(&above[(row - 1) * dst_stride..][..bw]);
    }
}

fn place(draw: &mut Draw, edge: i32, have1: i32, have2: i32, b: i32) -> (isize, isize) {
    let image = if edge & (have1 | have2) != 0 { 160 } else { 1 + draw.next() % (b - 2) };
    let at = match edge & (have1 | have2) {
        0 => -(1 + draw.next() % (b - image - 1)),
        both if both == have1 | have2 => draw.next() % (image - b + 1),
        one if one == have1 => (image - b) + 1 + draw.next() % (b - 1),
        _ => -(1 + draw.next() % (b - 1)),
    };
    (image as isize, at as isize)
}

type Kernel = fn(usize, usize, isize, isize, isize, isize, &mut [u8], usize, &[u8], usize);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut image = vec![0u8; 160 * 160];
    for p in image.iter_mut() {
        *p = (draw.next() % 256) as u8;
    }
    let mut placed = [(0isize, 0isize, 0isize, 0isize); SETS];
    for (s, placed) in placed.iter_mut().enumerate() {
        let edge = 1 << (s % 4);
        let (image_w, at_x) = place(&mut draw, edge, HAVE_LEFT, HAVE_RIGHT, BW as i32);
        let (image_h, at_y) = place(&mut draw, edge, HAVE_TOP, HAVE_BOTTOM, BH as i32);
        *placed = (image_w, image_h, at_x, at_y);
    }
    let mut dst = vec![[0u8; BH * DST_STRIDE]; SETS];
    let kernel = black_box(emu_edge as Kernel);
    for c in 0..calls {
        let s = c % SETS;
        let (image_w, image_h, at_x, at_y) = placed[s];
        kernel(BW, BH, image_w, image_h, at_x, at_y, &mut dst[s], DST_STRIDE, &image, 160);
    }
    let mut fold = Fold::new();
    for block in &dst {
        for y in 0..BH {
            for &v in &block[y * DST_STRIDE..][..BW] {
                fold.add(v as i32);
            }
        }
    }
    fold.shown()
}
