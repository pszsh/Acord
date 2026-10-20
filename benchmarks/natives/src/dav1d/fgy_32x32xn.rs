use std::hint::black_box;

use super::fg::{
    draw_points, generate_grain_y, get_random_number, round2, sample_lut, FilmGrainData, Grain, FG_BLOCK_SIZE, GRAIN_HEIGHT, GRAIN_WIDTH,
    SCALING_SIZE,
};
use super::{iclip, Draw, Fold, SETS};

const FG_STRIDE: usize = 128;
const FG_ROWS: usize = 32;
const FG_PW: usize = 64;

#[allow(clippy::too_many_arguments)]
pub(crate) fn fgy_32x32xn(
    dst: &mut [u8],
    src: &[u8],
    stride: usize,
    data: &FilmGrainData,
    pw: usize,
    scaling: &[u8; SCALING_SIZE],
    grain_lut: &Grain,
    bh: usize,
    row_num: i32,
) {
    let rows = 1 + (data.overlap_flag && row_num > 0) as usize;
    let bitdepth_min_8 = 0;
    let grain_ctr = 128 << bitdepth_min_8;
    let (grain_min, grain_max) = (-grain_ctr, grain_ctr - 1);
    let (min_value, max_value) = match data.clip_to_restricted_range {
        true => (16 << bitdepth_min_8, 235 << bitdepth_min_8),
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
    const W: [[i32; 2]; 2] = [[27, 17], [17, 27]];
    let blend = |old: i32, grain: i32, w: [i32; 2]| iclip(round2(old * w[0] + grain * w[1], 5), grain_min, grain_max);
    let add_noise = |dst: &mut [u8], at: usize, grain: i32| {
        let s = src[at] as i32;
        let noise = round2(scaling[s as usize] as i32 * grain, data.scaling_shift);
        dst[at] = iclip(s + noise, min_value, max_value) as u8;
    };
    let mut offsets = [[0i32; 2]; 2];
    for bx in (0..pw).step_by(FG_BLOCK_SIZE) {
        let bw = FG_BLOCK_SIZE.min(pw - bx);
        if data.overlap_flag && bx != 0 {
            for i in 0..rows {
                offsets[1][i] = offsets[0][i];
            }
        }
        for i in 0..rows {
            offsets[0][i] = get_random_number(8, &mut seed[i]);
        }
        let ystart = if data.overlap_flag && row_num != 0 { 2.min(bh) } else { 0 };
        let xstart = if data.overlap_flag && bx != 0 { 2.min(bw) } else { 0 };
        let sample = |bx: usize, by: usize, x: usize, y: usize| sample_lut(grain_lut, &offsets, 0, 0, bx, by, x, y);
        for y in ystart..bh {
            for x in xstart..bw {
                add_noise(dst, y * stride + x + bx, sample(0, 0, x, y));
            }
            for (x, &wx) in W.iter().enumerate().take(xstart) {
                let grain = blend(sample(1, 0, x, y), sample(0, 0, x, y), wx);
                add_noise(dst, y * stride + x + bx, grain);
            }
        }
        for (y, &wy) in W.iter().enumerate().take(ystart) {
            for x in xstart..bw {
                let grain = blend(sample(0, 1, x, y), sample(0, 0, x, y), wy);
                add_noise(dst, y * stride + x + bx, grain);
            }
            for (x, &wx) in W.iter().enumerate().take(xstart) {
                let top = blend(sample(1, 1, x, y), sample(0, 1, x, y), wx);
                let grain = blend(sample(1, 0, x, y), sample(0, 0, x, y), wx);
                add_noise(dst, y * stride + x + bx, blend(top, grain, wy));
            }
        }
    }
}

type Kernel = fn(&mut [u8], &[u8], usize, &FilmGrainData, usize, &[u8; SCALING_SIZE], &Grain, usize, i32);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut grain_luts = vec![[[0i8; GRAIN_WIDTH]; GRAIN_HEIGHT]; SETS];
    let mut scalings = vec![[0u8; SCALING_SIZE]; SETS];
    let mut srcs = vec![[0u8; FG_ROWS * FG_STRIDE]; SETS];
    let mut fg_data = Vec::with_capacity(SETS);
    for s in 0..SETS {
        let mut data = FilmGrainData {
            seed: (draw.next() & 0xFFFF) as u32,
            grain_scale_shift: draw.next() & 3,
            ar_coeff_shift: ((draw.next() & 3) + 6) as u64,
            ar_coeff_lag: draw.next() & 3,
            ..Default::default()
        };
        let num_y_pos = (2 * data.ar_coeff_lag * (data.ar_coeff_lag + 1)) as usize;
        for c in &mut data.ar_coeffs_y[..num_y_pos] {
            *c = ((draw.next() & 0xff) - 128) as i8;
        }
        generate_grain_y(&mut grain_luts[s], &data);
        data.num_y_points = 2 + draw.next() % 13;
        draw_points(&mut data.y_points[..data.num_y_points as usize], &mut scalings[s], &mut draw);
        data.clip_to_restricted_range = draw.next() & 1 != 0;
        data.scaling_shift = ((draw.next() & 3) + 8) as u64;
        data.overlap_flag = true;
        for p in srcs[s].iter_mut() {
            *p = (draw.next() & 0xff) as u8;
        }
        fg_data.push(data);
    }
    let kernel = black_box(fgy_32x32xn as Kernel);
    let mut dsts = vec![[0u8; FG_ROWS * FG_STRIDE]; SETS];
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut dsts[s], &srcs[s], FG_STRIDE, &fg_data[s], FG_PW, &scalings[s], &grain_luts[s], FG_ROWS, 1);
    }
    let mut fold = Fold::new();
    for block in &dsts {
        for row in block.as_chunks::<FG_STRIDE>().0 {
            for &v in &row[..FG_PW] {
                fold.add(v as i32);
            }
        }
    }
    fold.shown()
}
