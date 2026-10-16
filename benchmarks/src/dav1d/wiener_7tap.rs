use std::hint::black_box;

use super::{iclip, iclip_u8, Draw, Fold, SETS};

const LR_HAVE_LEFT: u32 = 1 << 0;
const LR_HAVE_RIGHT: u32 = 1 << 1;
const LR_HAVE_TOP: u32 = 1 << 2;
const LR_HAVE_BOTTOM: u32 = 1 << 3;

const REST_UNIT_STRIDE: usize = 390;
const LR_W: usize = 256;
const LR_H: usize = 64;
const LR_STRIDE: usize = LR_W + 8;

pub(crate) struct Scratch {
    hor: [u16; 6 * REST_UNIT_STRIDE],
    tmp: [u16; REST_UNIT_STRIDE],
}

struct Source<'a> {
    pixels: &'a [u8],
    at: usize,
}

impl Source<'_> {
    fn px(&self, idx: isize) -> i32 {
        self.pixels[self.at.wrapping_add_signed(idx)] as i32
    }
}

fn wiener_filter_h(dst: &mut [u16], left: Option<&[u8; 4]>, src: &Source, fh: &[i16; 8], w: usize, edges: u32) {
    let bitdepth = 8;
    let round_bits_h = 3 + (bitdepth == 12) as i32 * 2;
    let rounding_off_h = 1 << (round_bits_h - 1);
    let clip_limit = 1 << (bitdepth + 1 + 7 - round_bits_h);
    let w = w as isize;
    let finish = |sum: i32| iclip((sum + rounding_off_h) >> round_bits_h, 0, clip_limit - 1) as u16;
    if w < 6 {
        for x in 0..w {
            let mut sum = (1 << (bitdepth + 6)) + src.px(x) * 128;
            for (i, &f) in fh[..7].iter().enumerate() {
                let idx = x + i as isize - 3;
                let f = f as i32;
                sum += if idx < 0 {
                    if edges & LR_HAVE_LEFT == 0 {
                        src.px(0) * f
                    } else if let Some(left) = left {
                        left[(4 + idx) as usize] as i32 * f
                    } else {
                        src.px(idx) * f
                    }
                } else if idx >= w && edges & LR_HAVE_RIGHT == 0 {
                    src.px(w - 1) * f
                } else {
                    src.px(idx) * f
                };
            }
            dst[x as usize] = finish(sum);
        }
        return;
    }
    let mut start = 3;
    if edges & LR_HAVE_LEFT == 0 {
        for x in 0..3 {
            let mut sum = (1 << (bitdepth + 6)) + src.px(x) * 128;
            for (i, &f) in fh[..7].iter().enumerate() {
                let idx = x + i as isize - 3;
                sum += if idx < 0 { src.px(0) } else { src.px(idx) } * f as i32;
            }
            dst[x as usize] = finish(sum);
        }
    } else if let Some(left) = left {
        for x in 0..3 {
            let mut sum = (1 << (bitdepth + 6)) + src.px(x) * 128;
            for (i, &f) in fh[..7].iter().enumerate() {
                let idx = x + i as isize - 3;
                sum += if idx < 0 { left[(4 + idx) as usize] as i32 } else { src.px(idx) } * f as i32;
            }
            dst[x as usize] = finish(sum);
        }
    } else {
        start = 0;
    }
    let end = if edges & LR_HAVE_RIGHT != 0 { w } else { w - 3 };
    if start < end {
        let span = &src.pixels[src.at.wrapping_add_signed(start - 3)..][..(end - start) as usize + 6];
        for (d, window) in dst[start as usize..end as usize].iter_mut().zip(span.windows(7)) {
            let window: &[u8; 7] = window.try_into().unwrap();
            let mut sum = (1 << (bitdepth + 6)) + window[3] as i32 * 128;
            for (&p, &f) in window.iter().zip(&fh[..7]) {
                sum += p as i32 * f as i32;
            }
            *d = finish(sum);
        }
    }
    for x in end..w {
        let mut sum = (1 << (bitdepth + 6)) + src.px(x) * 128;
        for (i, &f) in fh[..7].iter().enumerate() {
            let idx = x + i as isize - 3;
            sum += if idx >= w { src.px(w - 1) } else { src.px(idx) } * f as i32;
        }
        dst[x as usize] = finish(sum);
    }
}

fn stored_rows<'a>(hor: &'a [u16], ptrs: &[usize; 7], w: usize) -> [&'a [u16]; 6] {
    [
        &hor[ptrs[0]..][..w],
        &hor[ptrs[1]..][..w],
        &hor[ptrs[2]..][..w],
        &hor[ptrs[3]..][..w],
        &hor[ptrs[4]..][..w],
        &hor[ptrs[5]..][..w],
    ]
}

fn wiener_filter_v(p: &mut [u8], ptrs: &mut [usize; 7], hor: &[u16], fv: &[i16; 8], w: usize) {
    let bitdepth = 8;
    let round_bits_v = 11 - (bitdepth == 12) as i32 * 2;
    let rounding_off_v = 1 << (round_bits_v - 1);
    let round_offset = 1 << (bitdepth + (round_bits_v - 1));
    let rows = stored_rows(hor, ptrs, w);
    for (i, p) in p[..w].iter_mut().enumerate() {
        let mut sum = -round_offset;
        for (row, &f) in rows.iter().zip(&fv[..6]) {
            sum += row[i] as i32 * f as i32;
        }
        sum += rows[5][i] as i32 * fv[6] as i32;
        *p = iclip_u8((sum + rounding_off_v) >> round_bits_v) as u8;
    }
    for i in 0..5 {
        ptrs[i] = ptrs[i + 1];
    }
}

#[allow(clippy::too_many_arguments)]
fn wiener_filter_hv(
    p: &mut [u8],
    ptrs: &mut [usize; 7],
    scratch: &mut Scratch,
    left: Option<&[u8; 4]>,
    src: &Source,
    filter: &[[i16; 8]; 2],
    w: usize,
    edges: u32,
) {
    let bitdepth = 8;
    let round_bits_v = 11 - (bitdepth == 12) as i32 * 2;
    let rounding_off_v = 1 << (round_bits_v - 1);
    let round_offset = 1 << (bitdepth + (round_bits_v - 1));
    let (fh, fv) = (&filter[0], &filter[1]);
    wiener_filter_h(&mut scratch.tmp, left, src, fh, w, edges);
    let rows = stored_rows(&scratch.hor, ptrs, w);
    let fresh = &scratch.tmp[..w];
    for ((i, p), &t) in p[..w].iter_mut().enumerate().zip(fresh) {
        let mut sum = -round_offset;
        for (row, &f) in rows.iter().zip(&fv[..6]) {
            sum += row[i] as i32 * f as i32;
        }
        sum += t as i32 * fv[6] as i32;
        *p = iclip_u8((sum + rounding_off_v) >> round_bits_v) as u8;
    }
    scratch.hor[ptrs[6]..][..REST_UNIT_STRIDE].copy_from_slice(&scratch.tmp);
    for i in 0..6 {
        ptrs[i] = ptrs[i + 1];
    }
    ptrs[6] = ptrs[0];
}

enum Tail {
    One,
    Two,
    Three,
}

#[allow(clippy::too_many_arguments)]
fn wiener(
    p: &mut [u8],
    p_at: usize,
    stride: usize,
    left: &[[u8; 4]],
    lpf: &[u8],
    lpf_at: usize,
    w: usize,
    h: usize,
    filter: &[[i16; 8]; 2],
    edges: u32,
    scratch: &mut Scratch,
) {
    let rows = |i: usize| i * REST_UNIT_STRIDE;
    let mut ptrs = [0usize; 7];
    let (fh, fv) = (&filter[0], &filter[1]);
    let mut lpf_bottom = lpf_at + 6 * stride;
    let mut src = p_at;
    let mut p_at = p_at;
    let mut left_at = 0;
    let mut h = h as isize;
    let row_h = |scratch: &mut Scratch, row: usize, left: Option<&[u8; 4]>, pixels: &[u8], at: usize| {
        wiener_filter_h(&mut scratch.hor[rows(row)..], left, &Source { pixels, at }, fh, w, edges);
    };
    let tail = 'body: {
        if edges & LR_HAVE_TOP != 0 {
            ptrs[..6].copy_from_slice(&[rows(0), rows(0), rows(1), rows(2), rows(2), rows(2)]);
            row_h(scratch, 0, None, lpf, lpf_at);
            row_h(scratch, 1, None, lpf, lpf_at + stride);
            row_h(scratch, 2, Some(&left[left_at]), p, src);
            left_at += 1;
            src += stride;
            h -= 1;
            if h <= 0 {
                break 'body Tail::One;
            }
            ptrs[4] = rows(3);
            ptrs[5] = rows(3);
            row_h(scratch, 3, Some(&left[left_at]), p, src);
            left_at += 1;
            src += stride;
            h -= 1;
            if h <= 0 {
                break 'body Tail::Two;
            }
            ptrs[5] = rows(4);
            row_h(scratch, 4, Some(&left[left_at]), p, src);
            left_at += 1;
            src += stride;
            h -= 1;
            if h <= 0 {
                break 'body Tail::Three;
            }
        } else {
            ptrs[..6].fill(rows(0));
            row_h(scratch, 0, Some(&left[left_at]), p, src);
            left_at += 1;
            src += stride;
            h -= 1;
            if h <= 0 {
                break 'body Tail::One;
            }
            ptrs[4] = rows(1);
            ptrs[5] = rows(1);
            row_h(scratch, 1, Some(&left[left_at]), p, src);
            left_at += 1;
            src += stride;
            h -= 1;
            if h <= 0 {
                break 'body Tail::Two;
            }
            ptrs[5] = rows(2);
            row_h(scratch, 2, Some(&left[left_at]), p, src);
            left_at += 1;
            src += stride;
            h -= 1;
            if h <= 0 {
                break 'body Tail::Three;
            }
            for row in [3, 4] {
                ptrs[6] = rows(row);
                let (done, ahead) = p.split_at_mut(src);
                wiener_filter_hv(&mut done[p_at..], &mut ptrs, scratch, Some(&left[left_at]), &Source { pixels: ahead, at: 0 }, filter, w, edges);
                left_at += 1;
                src += stride;
                p_at += stride;
                h -= 1;
                if h <= 0 {
                    break 'body Tail::Three;
                }
            }
        }
        ptrs[6] = ptrs[5] + REST_UNIT_STRIDE;
        loop {
            let (done, ahead) = p.split_at_mut(src);
            wiener_filter_hv(&mut done[p_at..], &mut ptrs, scratch, Some(&left[left_at]), &Source { pixels: ahead, at: 0 }, filter, w, edges);
            left_at += 1;
            src += stride;
            p_at += stride;
            h -= 1;
            if h <= 0 {
                break;
            }
        }
        if edges & LR_HAVE_BOTTOM == 0 {
            break 'body Tail::Three;
        }
        for _ in 0..2 {
            wiener_filter_hv(&mut p[p_at..], &mut ptrs, scratch, None, &Source { pixels: lpf, at: lpf_bottom }, filter, w, edges);
            lpf_bottom += stride;
            p_at += stride;
        }
        Tail::One
    };
    let count = match tail {
        Tail::One => 1,
        Tail::Two => 2,
        Tail::Three => 3,
    };
    for _ in 0..count {
        wiener_filter_v(&mut p[p_at..], &mut ptrs, &scratch.hor, fv, w);
        p_at += stride;
    }
}

fn init_tmp(buf: &mut [u8], stride: usize, w: usize, h: usize, bitdepth_max: i32, draw: &mut Draw) {
    let noise_mask = bitdepth_max >> 4;
    let x_off = draw.next() & 7;
    let y_off = draw.next() & 7;
    for y in 0..h {
        for (x, b) in buf[y * stride..][..w].iter_mut().enumerate() {
            let pattern = if ((x as i32 + x_off) ^ (y as i32 + y_off)) & 8 != 0 { bitdepth_max } else { 0 };
            *b = (pattern ^ (draw.next() & noise_mask)) as u8;
        }
    }
}

type Kernel = fn(&mut [u8], usize, usize, &[[u8; 4]], &[u8], usize, usize, usize, &[[i16; 8]; 2], u32, &mut Scratch);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut blocks = vec![[0u8; LR_H * LR_STRIDE]; SETS];
    let mut above_below = vec![[0u8; 8 * LR_STRIDE]; SETS];
    let mut lefts = vec![[[0u8; 4]; LR_H]; SETS];
    let mut params = vec![[[0i16; 8]; 2]; SETS];
    for s in 0..SETS {
        let filter = &mut params[s];
        filter[0][0] = ((draw.next() & 15) - 5) as i16;
        filter[0][6] = filter[0][0];
        filter[0][1] = ((draw.next() & 31) - 23) as i16;
        filter[0][5] = filter[0][1];
        filter[0][2] = ((draw.next() & 63) - 17) as i16;
        filter[0][4] = filter[0][2];
        filter[0][3] = -(filter[0][0] + filter[0][1] + filter[0][2]) * 2;
        filter[1][0] = ((draw.next() & 15) - 5) as i16;
        filter[1][6] = filter[1][0];
        filter[1][1] = ((draw.next() & 31) - 23) as i16;
        filter[1][5] = filter[1][1];
        filter[1][2] = ((draw.next() & 63) - 17) as i16;
        filter[1][4] = filter[1][2];
        filter[1][3] = 128 - (filter[1][0] + filter[1][1] + filter[1][2]) * 2;
        init_tmp(&mut blocks[s], LR_STRIDE, LR_STRIDE, LR_H, 0xff, &mut draw);
        init_tmp(&mut above_below[s], LR_STRIDE, LR_STRIDE, 8, 0xff, &mut draw);
        init_tmp(lefts[s].as_flattened_mut(), 4, 4, LR_H, 0xff, &mut draw);
    }
    let kernel = black_box(wiener as Kernel);
    let mut scratch = Box::new(Scratch { hor: [0; 6 * REST_UNIT_STRIDE], tmp: [0; REST_UNIT_STRIDE] });
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut blocks[s], 4, LR_STRIDE, &lefts[s], &above_below[s], 4, LR_W, LR_H, &params[s], 0xf, &mut scratch);
    }
    let mut fold = Fold::new();
    for block in &blocks {
        for &v in block {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
