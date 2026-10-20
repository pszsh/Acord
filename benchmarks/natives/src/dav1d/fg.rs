use super::tables::GAUSSIAN_SEQUENCE;
use super::{iclip, Draw};

pub(crate) const GRAIN_WIDTH: usize = 82;
pub(crate) const GRAIN_HEIGHT: usize = 73;
pub(crate) const SUB_GRAIN_WIDTH: usize = 44;
pub(crate) const SUB_GRAIN_HEIGHT: usize = 38;
pub(crate) const FG_BLOCK_SIZE: usize = 32;
pub(crate) const SCALING_SIZE: usize = 256;

pub(crate) type Grain = [[i8; GRAIN_WIDTH]; GRAIN_HEIGHT];

#[derive(Clone, Default)]
pub(crate) struct FilmGrainData {
    pub(crate) seed: u32,
    pub(crate) num_y_points: i32,
    pub(crate) y_points: [[u8; 2]; 14],
    pub(crate) chroma_scaling_from_luma: bool,
    pub(crate) num_uv_points: [i32; 2],
    pub(crate) uv_points: [[[u8; 2]; 10]; 2],
    pub(crate) scaling_shift: u64,
    pub(crate) ar_coeff_lag: i32,
    pub(crate) ar_coeffs_y: [i8; 24],
    pub(crate) ar_coeffs_uv: [[i8; 28]; 2],
    pub(crate) ar_coeff_shift: u64,
    pub(crate) grain_scale_shift: i32,
    pub(crate) uv_mult: [i32; 2],
    pub(crate) uv_luma_mult: [i32; 2],
    pub(crate) uv_offset: [i32; 2],
    pub(crate) overlap_flag: bool,
    pub(crate) clip_to_restricted_range: bool,
}

pub(crate) fn get_random_number(bits: i32, state: &mut u32) -> i32 {
    let r = *state as i32;
    let bit = ((r ^ (r >> 1) ^ (r >> 3) ^ (r >> 12)) & 1) as u32;
    *state = (r >> 1) as u32 | (bit << 15);
    ((*state >> (16 - bits)) & ((1 << bits) - 1)) as i32
}

pub(crate) fn round2(x: i32, shift: u64) -> i32 {
    (x + ((1 << shift) >> 1)) >> shift
}

pub(crate) fn generate_grain_y(buf: &mut Grain, data: &FilmGrainData) {
    let bitdepth_min_8 = 0;
    let mut seed = data.seed;
    let shift = 4 - bitdepth_min_8 + data.grain_scale_shift;
    let grain_ctr = 128 << bitdepth_min_8;
    let (grain_min, grain_max) = (-grain_ctr, grain_ctr - 1);
    for row in buf.iter_mut() {
        for g in row.iter_mut() {
            let value = get_random_number(11, &mut seed);
            *g = round2(GAUSSIAN_SEQUENCE[value as usize] as i32, shift as u64) as i8;
        }
    }
    let ar_pad = 3;
    let ar_lag = data.ar_coeff_lag;
    assert!((0..=ar_pad as i32).contains(&ar_lag));
    let lag = ar_lag as usize;
    for y in ar_pad..GRAIN_HEIGHT {
        for x in ar_pad..GRAIN_WIDTH - ar_pad {
            let mut coeff = &data.ar_coeffs_y[..];
            let mut sum = 0;
            for above in (0..=lag).rev() {
                let taps = if above == 0 { lag } else { 2 * lag + 1 };
                let (row_coeffs, rest) = coeff.split_at(taps);
                for (&c, &g) in row_coeffs.iter().zip(&buf[y - above][x - lag..][..taps]) {
                    sum += c as i32 * g as i32;
                }
                coeff = rest;
            }
            let grain = buf[y][x] as i32 + round2(sum, data.ar_coeff_shift);
            buf[y][x] = iclip(grain, grain_min, grain_max) as i8;
        }
    }
}

#[inline(never)]
pub(crate) fn generate_grain_uv(buf: &mut Grain, buf_y: &Grain, data: &FilmGrainData, uv: usize, subx: usize, suby: usize) {
    let bitdepth_min_8 = 0;
    let mut seed = data.seed ^ if uv != 0 { 0x49d8 } else { 0xb524 };
    let shift = 4 - bitdepth_min_8 + data.grain_scale_shift;
    let grain_ctr = 128 << bitdepth_min_8;
    let (grain_min, grain_max) = (-grain_ctr, grain_ctr - 1);
    let chroma_w = if subx != 0 { SUB_GRAIN_WIDTH } else { GRAIN_WIDTH };
    let chroma_h = if suby != 0 { SUB_GRAIN_HEIGHT } else { GRAIN_HEIGHT };
    for row in &mut buf[..chroma_h] {
        for g in &mut row[..chroma_w] {
            let value = get_random_number(11, &mut seed);
            *g = round2(GAUSSIAN_SEQUENCE[value as usize] as i32, shift as u64) as i8;
        }
    }
    let ar_pad = 3;
    let ar_lag = data.ar_coeff_lag;
    assert!((0..=ar_pad as i32).contains(&ar_lag));
    let lag = ar_lag as usize;
    for y in ar_pad..chroma_h {
        for x in ar_pad..chroma_w - ar_pad {
            let mut coeff = &data.ar_coeffs_uv[uv][..];
            let mut sum = 0;
            for above in (0..=lag).rev() {
                let taps = if above == 0 { lag } else { 2 * lag + 1 };
                let (row_coeffs, rest) = coeff.split_at(taps);
                for (&c, &g) in row_coeffs.iter().zip(&buf[y - above][x - lag..][..taps]) {
                    sum += c as i32 * g as i32;
                }
                coeff = rest;
            }
            if data.num_y_points != 0 {
                let luma_x = ((x - ar_pad) << subx) + ar_pad;
                let luma_y = ((y - ar_pad) << suby) + ar_pad;
                let mut luma = 0;
                for row in &buf_y[luma_y..=luma_y + suby] {
                    for &g in &row[luma_x..=luma_x + subx] {
                        luma += g as i32;
                    }
                }
                sum += round2(luma, (subx + suby) as u64) * coeff[0] as i32;
            }
            let grain = buf[y][x] as i32 + round2(sum, data.ar_coeff_shift);
            buf[y][x] = iclip(grain, grain_min, grain_max) as i8;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn sample_lut(grain_lut: &Grain, offsets: &[[i32; 2]; 2], subx: usize, suby: usize, bx: usize, by: usize, x: usize, y: usize) -> i32 {
    let randval = offsets[bx][by];
    let offx = 3 + (2 >> subx) * (3 + (randval >> 4)) as usize;
    let offy = 3 + (2 >> suby) * (3 + (randval & 0xF)) as usize;
    grain_lut[offy + y + (FG_BLOCK_SIZE >> suby) * by][offx + x + (FG_BLOCK_SIZE >> subx) * bx] as i32
}

pub(crate) fn generate_scaling(points: &[[u8; 2]], scaling: &mut [u8; SCALING_SIZE]) {
    let Some((first, last)) = points.first().zip(points.last()) else {
        scaling.fill(0);
        return;
    };
    scaling[..first[0] as usize].fill(first[1]);
    for pair in points.windows(2) {
        let (bx, by) = (pair[0][0] as i32, pair[0][1] as i32);
        let (ex, ey) = (pair[1][0] as i32, pair[1][1] as i32);
        let dx = ex - bx;
        let dy = ey - by;
        assert!(dx > 0);
        let delta = dy * ((0x10000 + (dx >> 1)) / dx);
        let mut d = 0x8000;
        for s in &mut scaling[bx as usize..ex as usize] {
            *s = (by + (d >> 16)) as u8;
            d += delta;
        }
    }
    scaling[last[0] as usize..].fill(last[1]);
}

pub(crate) fn draw_points(points: &mut [[u8; 2]], scaling: &mut [u8; SCALING_SIZE], draw: &mut Draw) {
    let num = points.len() as i32;
    let pad = 0xff / num;
    for (n, point) in points.iter_mut().enumerate() {
        point[0] = (0xff * n as i32 / num + draw.next() % pad) as u8;
        point[1] = (draw.next() & 0xff) as u8;
    }
    generate_scaling(points, scaling);
}
