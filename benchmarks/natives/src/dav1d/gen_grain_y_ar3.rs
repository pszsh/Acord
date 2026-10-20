use std::hint::black_box;

use super::fg::{generate_grain_y, FilmGrainData, Grain, GRAIN_HEIGHT, GRAIN_WIDTH};
use super::{Draw, Fold, SETS};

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
        fg_data.push(FilmGrainData { seed, ar_coeff_lag, ar_coeffs_y, ar_coeff_shift, grain_scale_shift, ..Default::default() });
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
