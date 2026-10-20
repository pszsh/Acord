use std::hint::black_box;

use super::fg::{
    draw_points, generate_grain_uv, generate_grain_y, get_random_number, round2, sample_lut, FilmGrainData, Grain, FG_BLOCK_SIZE, GRAIN_HEIGHT,
    GRAIN_WIDTH, SCALING_SIZE,
};
use super::{iclip, iclip_u8, Draw, Fold, SETS};

const FG_STRIDE: usize = 128;
const FG_ROWS: usize = 32;
const FG_PW: usize = 64;

pub(crate) struct Luma<'a> {
    pixels: &'a [u8],
    stride: usize,
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn fguv_32x32xn(
    dst: &mut [u8],
    src: &[u8],
    stride: usize,
    data: &FilmGrainData,
    pw: usize,
    scaling: &[u8; SCALING_SIZE],
    grain_lut: &Grain,
    bh: usize,
    row_num: i32,
    luma: &Luma,
    uv: usize,
    is_id: bool,
    sx: usize,
    sy: usize,
) {
    let rows = 1 + (data.overlap_flag && row_num > 0) as usize;
    let bitdepth_min_8 = 0;
    let grain_ctr = 128 << bitdepth_min_8;
    let (grain_min, grain_max) = (-grain_ctr, grain_ctr - 1);
    let (min_value, max_value) = match data.clip_to_restricted_range {
        true => (16 << bitdepth_min_8, (if is_id { 235 } else { 240 }) << bitdepth_min_8),
        false => (0, 255),
    };
    let mut seed = [0u32; 2];
    for (i, s) in seed[..rows].iter_mut().enumerate() {
        let row = row_num - i as i32;
        *s = data.seed;
        *s ^= (((row * 37 + 178) & 0xFF) << 8) as u32;
        *s ^= ((row * 173 + 105) & 0xFF) as u32;
    }
    assert!(stride.is_multiple_of(FG_BLOCK_SIZE));
    const W: [[[i32; 2]; 2]; 2] = [[[27, 17], [17, 27]], [[23, 22], [0, 0]]];
    let blend = |old: i32, grain: i32, w: [i32; 2]| iclip(round2(old * w[0] + grain * w[1], 5), grain_min, grain_max);
    let add_noise = |dst: &mut [u8], bx: usize, x: usize, y: usize, grain: i32| {
        let at = ((y << sy) * luma.stride) + ((bx + x) << sx);
        let mut avg = luma.pixels[at] as i32;
        if sx != 0 {
            avg = (avg + luma.pixels[at + 1] as i32 + 1) >> 1;
        }
        let at = y * stride + bx + x;
        let s = src[at] as i32;
        let mut val = avg;
        if !data.chroma_scaling_from_luma {
            let combined = avg * data.uv_luma_mult[uv] + s * data.uv_mult[uv];
            val = iclip_u8((combined >> 6) + data.uv_offset[uv] * (1 << bitdepth_min_8));
        }
        let noise = round2(scaling[val as usize] as i32 * grain, data.scaling_shift);
        dst[at] = iclip(s + noise, min_value, max_value) as u8;
    };
    let mut offsets = [[0i32; 2]; 2];
    for bx in (0..pw).step_by(FG_BLOCK_SIZE >> sx) {
        let bw = (FG_BLOCK_SIZE >> sx).min(pw - bx);
        if data.overlap_flag && bx != 0 {
            for i in 0..rows {
                offsets[1][i] = offsets[0][i];
            }
        }
        for i in 0..rows {
            offsets[0][i] = get_random_number(8, &mut seed[i]);
        }
        let ystart = if data.overlap_flag && row_num != 0 { (2 >> sy).min(bh) } else { 0 };
        let xstart = if data.overlap_flag && bx != 0 { (2 >> sx).min(bw) } else { 0 };
        let sample = |bx: usize, by: usize, x: usize, y: usize| sample_lut(grain_lut, &offsets, sx, sy, bx, by, x, y);
        for y in ystart..bh {
            for x in xstart..bw {
                add_noise(dst, bx, x, y, sample(0, 0, x, y));
            }
            for (x, &wx) in W[sx].iter().enumerate().take(xstart) {
                let grain = blend(sample(1, 0, x, y), sample(0, 0, x, y), wx);
                add_noise(dst, bx, x, y, grain);
            }
        }
        for (y, &wy) in W[sy].iter().enumerate().take(ystart) {
            for x in xstart..bw {
                let grain = blend(sample(0, 1, x, y), sample(0, 0, x, y), wy);
                add_noise(dst, bx, x, y, grain);
            }
            for (x, &wx) in W[sx].iter().enumerate().take(xstart) {
                let top = blend(sample(1, 1, x, y), sample(0, 1, x, y), wx);
                let grain = blend(sample(1, 0, x, y), sample(0, 0, x, y), wx);
                add_noise(dst, bx, x, y, blend(top, grain, wy));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn fguv_32x32xn_420(
    dst: &mut [u8],
    src: &[u8],
    stride: usize,
    data: &FilmGrainData,
    pw: usize,
    scaling: &[u8; SCALING_SIZE],
    grain_lut: &Grain,
    bh: usize,
    row_num: i32,
    luma: &Luma,
    uv_pl: usize,
    is_id: bool,
) {
    fguv_32x32xn(dst, src, stride, data, pw, scaling, grain_lut, bh, row_num, luma, uv_pl, is_id, 1, 1);
}

type Kernel = fn(&mut [u8], &[u8], usize, &FilmGrainData, usize, &[u8; SCALING_SIZE], &Grain, usize, i32, &Luma, usize, bool);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut luma_grain = [[0i8; GRAIN_WIDTH]; GRAIN_HEIGHT];
    let mut grain_luts = vec![[[0i8; GRAIN_WIDTH]; GRAIN_HEIGHT]; SETS];
    let mut scalings = vec![[0u8; SCALING_SIZE]; SETS];
    let mut srcs = vec![[0u8; FG_ROWS * FG_STRIDE]; SETS];
    let mut lumas = vec![[0u8; FG_ROWS * FG_STRIDE]; SETS];
    let mut planes = [0usize; SETS];
    let mut identities = [false; SETS];
    let mut fg_data = Vec::with_capacity(SETS);
    for s in 0..SETS {
        let seed = (draw.next() & 0xFFFF) as u32;
        let uv_pl = (draw.next() & 1) as usize;
        planes[s] = uv_pl;
        identities[s] = draw.next() & 1 != 0;
        let mut data = FilmGrainData {
            seed,
            grain_scale_shift: draw.next() & 3,
            ar_coeff_shift: ((draw.next() & 3) + 6) as u64,
            ar_coeff_lag: draw.next() & 3,
            num_y_points: 0,
            ..Default::default()
        };
        let num_y_pos = (2 * data.ar_coeff_lag * (data.ar_coeff_lag + 1)) as usize;
        for c in &mut data.ar_coeffs_y[..num_y_pos] {
            *c = ((draw.next() & 0xff) - 128) as i8;
        }
        for c in &mut data.ar_coeffs_uv[uv_pl][..num_y_pos + 1] {
            *c = ((draw.next() & 0xff) - 128) as i8;
        }
        generate_grain_y(&mut luma_grain, &data);
        generate_grain_uv(&mut grain_luts[s], &luma_grain, &data, uv_pl, 1, 1);
        data.num_uv_points[uv_pl] = 2 + draw.next() % 9;
        let points = data.num_uv_points[uv_pl] as usize;
        draw_points(&mut data.uv_points[uv_pl][..points], &mut scalings[s], &mut draw);
        data.uv_mult[uv_pl] = (draw.next() & 0xff) - 128;
        data.uv_luma_mult[uv_pl] = (draw.next() & 0xff) - 128;
        data.uv_offset[uv_pl] = (draw.next() & 0x1ff) - 256;
        data.clip_to_restricted_range = draw.next() & 1 != 0;
        data.scaling_shift = ((draw.next() & 3) + 8) as u64;
        data.chroma_scaling_from_luma = false;
        data.overlap_flag = true;
        for (src, luma) in srcs[s].iter_mut().zip(lumas[s].iter_mut()) {
            *src = (draw.next() & 0xff) as u8;
            *luma = (draw.next() & 0xff) as u8;
        }
        fg_data.push(data);
    }
    let kernel = black_box(fguv_32x32xn_420 as Kernel);
    let mut dsts = vec![[0u8; FG_ROWS * FG_STRIDE]; SETS];
    for c in 0..calls {
        let s = c % SETS;
        let luma = Luma { pixels: &lumas[s], stride: FG_STRIDE };
        kernel(&mut dsts[s], &srcs[s], FG_STRIDE, &fg_data[s], FG_PW >> 1, &scalings[s], &grain_luts[s], FG_ROWS >> 1, 1, &luma, planes[s], identities[s]);
    }
    let mut fold = Fold::new();
    for block in &dsts {
        for row in block.as_chunks::<FG_STRIDE>().0.iter().take(FG_ROWS >> 1) {
            for &v in &row[..FG_PW >> 1] {
                fold.add(v as i32);
            }
        }
    }
    fold.shown()
}
