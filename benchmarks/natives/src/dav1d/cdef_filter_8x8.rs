use std::hint::black_box;

use super::cdef::{apply_sign, init_tmp, ulog2, CDEF_HAVE_BOTTOM, CDEF_HAVE_LEFT, CDEF_HAVE_RIGHT, CDEF_HAVE_TOP};
use super::tables::CDEF_DIRECTIONS;
use super::{iclip, Draw, Fold, SETS};

const TMP: usize = 144;
const CDEF_SRC: usize = 16 * 10 + 16;
const CDEF_EDGE: usize = 16 * 2 + 16;

fn constrain(tap: i32, px: i32, threshold: i32, shift: i32) -> i32 {
    let adiff = tap.abs_diff(px) as i32;
    apply_sign(adiff.min((threshold - (adiff >> shift)).max(0)), tap - px)
}

fn fill(tmp: &mut [i16], at: isize, stride: isize, w: isize, h: isize) {
    for y in 0..h {
        for x in 0..w {
            tmp[(at + y * stride + x) as usize] = i16::MIN;
        }
    }
}

struct Edges<'a> {
    left: &'a [[u8; 2]],
    top: &'a [u8],
    top_at: isize,
    bottom: &'a [u8],
    bottom_at: isize,
    flags: u32,
}

#[allow(clippy::too_many_arguments)]
fn padding(tmp: &mut [i16], at: isize, tmp_stride: isize, src: &[u8], src_at: isize, src_stride: isize, edges: &Edges, w: isize, h: isize) {
    let (mut x_start, mut x_end, mut y_start, mut y_end) = (-2, w + 2, -2, h + 2);
    if edges.flags & CDEF_HAVE_TOP == 0 {
        fill(tmp, at - 2 - 2 * tmp_stride, tmp_stride, w + 4, 2);
        y_start = 0;
    }
    if edges.flags & CDEF_HAVE_BOTTOM == 0 {
        fill(tmp, at + h * tmp_stride - 2, tmp_stride, w + 4, 2);
        y_end -= 2;
    }
    if edges.flags & CDEF_HAVE_LEFT == 0 {
        fill(tmp, at + y_start * tmp_stride - 2, tmp_stride, 2, y_end - y_start);
        x_start = 0;
    }
    if edges.flags & CDEF_HAVE_RIGHT == 0 {
        fill(tmp, at + y_start * tmp_stride + w, tmp_stride, 2, y_end - y_start);
        x_end -= 2;
    }
    let mut top = edges.top_at;
    for y in y_start..0 {
        for x in x_start..x_end {
            tmp[(at + x + y * tmp_stride) as usize] = edges.top[(top + x) as usize] as i16;
        }
        top += src_stride;
    }
    for y in 0..h {
        for x in x_start..0 {
            tmp[(at + x + y * tmp_stride) as usize] = edges.left[y as usize][(2 + x) as usize] as i16;
        }
    }
    let (mut src_at, mut tmp_at) = (src_at, at);
    for y in 0..h {
        for x in (if y < h { 0 } else { x_start })..x_end {
            tmp[(tmp_at + x) as usize] = src[(src_at + x) as usize] as i16;
        }
        src_at += src_stride;
        tmp_at += tmp_stride;
    }
    let mut bottom = edges.bottom_at;
    for _ in h..y_end {
        for x in x_start..x_end {
            tmp[(tmp_at + x) as usize] = edges.bottom[(bottom + x) as usize] as i16;
        }
        bottom += src_stride;
        tmp_at += tmp_stride;
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn cdef_filter_block(
    dst: &mut [u8],
    dst_at: usize,
    dst_stride: usize,
    edges: &Edges,
    pri_strength: i32,
    sec_strength: i32,
    dir: usize,
    damping: i32,
    w: usize,
    h: usize,
    tmp_buf: &mut [i16; TMP],
) {
    let tmp_stride: usize = 12;
    assert!((w == 4 || w == 8) && (h == 4 || h == 8));
    let base = 2 * tmp_stride + 2;
    let cdef_dirs = &CDEF_DIRECTIONS[dir..];
    padding(tmp_buf, base as isize, tmp_stride as isize, dst, dst_at as isize, dst_stride as isize, edges, w as isize, h as isize);
    let tmp: &[i16] = tmp_buf;
    let at = |off: i8| base.wrapping_add_signed(off as isize);
    let (d2, d4, d0) = (cdef_dirs[2], cdef_dirs[4], cdef_dirs[0]);
    let pri_at = [[at(d2[0]), at(d2[0].wrapping_neg())], [at(d2[1]), at(d2[1].wrapping_neg())]];
    let sec_at = [
        [at(d4[0]), at(d4[0].wrapping_neg()), at(d0[0]), at(d0[0].wrapping_neg())],
        [at(d4[1]), at(d4[1].wrapping_neg()), at(d0[1]), at(d0[1].wrapping_neg())],
    ];
    if pri_strength != 0 {
        let bitdepth_min_8 = 0;
        let pri_tap = 4 - ((pri_strength >> bitdepth_min_8) & 1);
        let pri_shift = (damping - ulog2(pri_strength as u32)).max(0);
        if sec_strength != 0 {
            let sec_shift = damping - ulog2(sec_strength as u32);
            let strengths = Strengths { pri: pri_strength, pri_shift, sec: sec_strength, sec_shift };
            for y in 0..h {
                let r = y * tmp_stride;
                let pri = [
                    [tap_row(tmp, pri_at[0][0] + r, w), tap_row(tmp, pri_at[0][1] + r, w)],
                    [tap_row(tmp, pri_at[1][0] + r, w), tap_row(tmp, pri_at[1][1] + r, w)],
                ];
                let sec = [
                    [
                        tap_row(tmp, sec_at[0][0] + r, w),
                        tap_row(tmp, sec_at[0][1] + r, w),
                        tap_row(tmp, sec_at[0][2] + r, w),
                        tap_row(tmp, sec_at[0][3] + r, w),
                    ],
                    [
                        tap_row(tmp, sec_at[1][0] + r, w),
                        tap_row(tmp, sec_at[1][1] + r, w),
                        tap_row(tmp, sec_at[1][2] + r, w),
                        tap_row(tmp, sec_at[1][3] + r, w),
                    ],
                ];
                for (x, d) in dst[dst_at + y * dst_stride..][..w].iter_mut().enumerate() {
                    let px = *d as i32;
                    let (sum0, min, max) = pri_sec_taps(px, x, pri[0], sec[0], pri_tap, 2, &strengths, px, px);
                    let pri_tap = (pri_tap & 3) | 2;
                    let (sum1, min, max) = pri_sec_taps(px, x, pri[1], sec[1], pri_tap, 1, &strengths, min, max);
                    let sum = sum0 + sum1;
                    *d = iclip(px + ((sum - (sum < 0) as i32 + 8) >> 4), min, max) as u8;
                }
            }
        } else {
            for y in 0..h {
                let r = y * tmp_stride;
                let pri = [
                    [tap_row(tmp, pri_at[0][0] + r, w), tap_row(tmp, pri_at[0][1] + r, w)],
                    [tap_row(tmp, pri_at[1][0] + r, w), tap_row(tmp, pri_at[1][1] + r, w)],
                ];
                for (x, d) in dst[dst_at + y * dst_stride..][..w].iter_mut().enumerate() {
                    let px = *d as i32;
                    let mut sum = 0;
                    let mut pri_tap_k = pri_tap;
                    for taps in &pri {
                        sum += pri_tap_k * constrain(taps[0][x] as i32, px, pri_strength, pri_shift);
                        sum += pri_tap_k * constrain(taps[1][x] as i32, px, pri_strength, pri_shift);
                        pri_tap_k = (pri_tap_k & 3) | 2;
                    }
                    *d = (px + ((sum - (sum < 0) as i32 + 8) >> 4)) as u8;
                }
            }
        }
    } else {
        assert!(sec_strength != 0);
        let sec_shift = damping - ulog2(sec_strength as u32);
        for y in 0..h {
            let r = y * tmp_stride;
            let sec = [
                [
                    tap_row(tmp, sec_at[0][0] + r, w),
                    tap_row(tmp, sec_at[0][1] + r, w),
                    tap_row(tmp, sec_at[0][2] + r, w),
                    tap_row(tmp, sec_at[0][3] + r, w),
                ],
                [
                    tap_row(tmp, sec_at[1][0] + r, w),
                    tap_row(tmp, sec_at[1][1] + r, w),
                    tap_row(tmp, sec_at[1][2] + r, w),
                    tap_row(tmp, sec_at[1][3] + r, w),
                ],
            ];
            for (x, d) in dst[dst_at + y * dst_stride..][..w].iter_mut().enumerate() {
                let px = *d as i32;
                let mut sum = 0;
                for (k, taps) in sec.iter().enumerate() {
                    let sec_tap = 2 - k as i32;
                    for tap in taps {
                        sum += sec_tap * constrain(tap[x] as i32, px, sec_strength, sec_shift);
                    }
                }
                *d = (px + ((sum - (sum < 0) as i32 + 8) >> 4)) as u8;
            }
        }
    }
}

struct Strengths {
    pri: i32,
    pri_shift: i32,
    sec: i32,
    sec_shift: i32,
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn pri_sec_taps(
    px: i32,
    x: usize,
    pri: [&[i16]; 2],
    sec: [&[i16]; 4],
    pri_tap: i32,
    sec_tap: i32,
    strengths: &Strengths,
    mut min: i32,
    mut max: i32,
) -> (i32, i32, i32) {
    let mut sum = 0;
    for tap in pri {
        let p = tap[x] as i32;
        sum += pri_tap * constrain(p, px, strengths.pri, strengths.pri_shift);
        min = (p as u32).min(min as u32) as i32;
        max = p.max(max);
    }
    for tap in sec {
        let s = tap[x] as i32;
        sum += sec_tap * constrain(s, px, strengths.sec, strengths.sec_shift);
        min = (s as u32).min(min as u32) as i32;
        max = s.max(max);
    }
    (sum, min, max)
}

fn tap_row(tmp: &[i16], at: usize, w: usize) -> &[i16] {
    &tmp[at..][..w]
}

#[allow(clippy::too_many_arguments)]
fn cdef_filter_block_8x8(
    dst: &mut [u8],
    dst_at: usize,
    stride: usize,
    edges: &Edges,
    pri_strength: i32,
    sec_strength: i32,
    dir: usize,
    damping: i32,
    tmp_buf: &mut [i16; TMP],
) {
    cdef_filter_block(dst, dst_at, stride, edges, pri_strength, sec_strength, dir, damping, 8, 8, tmp_buf);
}

type Kernel = fn(&mut [u8], usize, usize, &Edges, i32, i32, usize, i32, &mut [i16; TMP]);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    const BENCHED: [u32; 3] = [0x5, 0xa, 0xf];
    let mut draw = Draw::new();
    let mut sources = vec![[0u8; CDEF_SRC]; SETS];
    let mut tops = vec![[0u8; CDEF_EDGE]; SETS];
    let mut bottoms = vec![[0u8; CDEF_EDGE]; SETS];
    let mut lefts = vec![[[0u8; 2]; 8]; SETS];
    let mut settings = Vec::with_capacity(SETS);
    for s in 0..SETS {
        init_tmp(&mut sources[s], 0xff, &mut draw);
        init_tmp(&mut tops[s], 0xff, &mut draw);
        init_tmp(&mut bottoms[s], 0xff, &mut draw);
        init_tmp(lefts[s].as_flattened_mut(), 0xff, &mut draw);
        let pri_strength = 1 + draw.next() % 15;
        let sec_strength = 1 << (draw.next() % 3);
        let damping = 3 + (draw.next() & 3);
        let damping = damping - (draw.next() & 1);
        let dir = (draw.next() % 8) as usize;
        let flags = BENCHED[(draw.next() % 3) as usize];
        settings.push((pri_strength, sec_strength, damping, dir, flags));
    }
    let kernel = black_box(cdef_filter_block_8x8 as Kernel);
    let mut filtered = vec![[0u8; CDEF_SRC]; SETS];
    let mut tmp = [0i16; TMP];
    for c in 0..calls {
        let s = c % SETS;
        let (pri_strength, sec_strength, damping, dir, flags) = settings[s];
        filtered[s].copy_from_slice(&sources[s]);
        let edges = Edges { left: &lefts[s], top: &tops[s], top_at: 8, bottom: &bottoms[s], bottom_at: 8, flags };
        kernel(&mut filtered[s], 8, 16, &edges, pri_strength, sec_strength, dir, damping, &mut tmp);
    }
    let mut fold = Fold::new();
    for block in &filtered {
        for &v in block {
            fold.add(v as i32);
        }
    }
    fold.shown()
}
