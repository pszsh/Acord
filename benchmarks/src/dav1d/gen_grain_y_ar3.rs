use std::hint::black_box;

use super::tables::GAUSSIAN_SEQUENCE;
use super::{iclip, Draw, Fold, SETS};

const GRAIN_WIDTH: usize = 82;
const GRAIN_HEIGHT: usize = 73;

type Grain = [[i8; GRAIN_WIDTH]; GRAIN_HEIGHT];

pub(crate) struct FilmGrainData {
    seed: u32,
    ar_coeff_lag: i32,
    ar_coeffs_y: [i8; 24],
    ar_coeff_shift: u64,
    grain_scale_shift: i32,
}

fn get_random_number(bits: i32, state: &mut u32) -> i32 {
    let r = *state as i32;
    let bit = (((r >> 0) ^ (r >> 1) ^ (r >> 3) ^ (r >> 12)) & 1) as u32;
    *state = (r >> 1) as u32 | (bit << 15);
    ((*state >> (16 - bits)) & ((1 << bits) - 1)) as i32
}

fn round2(x: i32, shift: u64) -> i32 {
    (x + ((1 << shift) >> 1)) >> shift
}

fn generate_grain_y(buf: &mut Grain, data: &FilmGrainData) {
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

type Kernel = fn(&mut Grain, &FilmGrainData);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut fg_data = Vec::with_capacity(SETS);
    for _ in 0..SETS {
        let seed = (draw.next() & 0xFFFF) as u32;
        let grain_scale_shift = draw.next() & 3;
        let ar_coeff_shift = ((draw.next() & 3) + 6) as u64;
        let ar_coeff_lag = 3;
        let num_y_pos = 2 * ar_coeff_lag * (ar_coeff_lag + 1);
        let mut ar_coeffs_y = [0i8; 24];
        for c in &mut ar_coeffs_y[..num_y_pos as usize] {
            *c = ((draw.next() & 0xff) - 128) as i8;
        }
        fg_data.push(FilmGrainData { seed, ar_coeff_lag, ar_coeffs_y, ar_coeff_shift, grain_scale_shift });
    }
    let kernel = black_box(generate_grain_y as Kernel);
    let mut grains = vec![[[0i8; GRAIN_WIDTH]; GRAIN_HEIGHT]; SETS];
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut grains[s], &fg_data[s]);
    }
    let mut fold = Fold::new();
    for grain in &grains {
        for row in grain {
            for &v in row {
                fold.add(v as i32);
            }
        }
    }
    fold.shown()
}
