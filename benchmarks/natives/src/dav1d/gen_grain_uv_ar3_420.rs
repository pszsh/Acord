use std::hint::black_box;

use super::fg::{generate_grain_uv, generate_grain_y, FilmGrainData, Grain, GRAIN_HEIGHT, GRAIN_WIDTH, SUB_GRAIN_HEIGHT, SUB_GRAIN_WIDTH};
use super::{Draw, Fold, SETS};

pub(crate) fn generate_grain_uv_420(buf: &mut Grain, buf_y: &Grain, data: &FilmGrainData, uv: usize) {
    generate_grain_uv(buf, buf_y, data, uv, 1, 1);
}

type Kernel = fn(&mut Grain, &Grain, &FilmGrainData, usize);

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut luma_grains = vec![[[0i8; GRAIN_WIDTH]; GRAIN_HEIGHT]; SETS];
    let mut fg_data = Vec::with_capacity(SETS);
    let mut planes = [0usize; SETS];
    for (luma, plane) in luma_grains.iter_mut().zip(planes.iter_mut()) {
        let mut data = FilmGrainData {
            seed: (draw.next() & 0xFFFF) as u32,
            num_y_points: draw.next() & 1,
            grain_scale_shift: draw.next() & 3,
            ar_coeff_shift: ((draw.next() & 3) + 6) as u64,
            ar_coeff_lag: 3,
            ..Default::default()
        };
        let num_y_pos = (2 * data.ar_coeff_lag * (data.ar_coeff_lag + 1)) as usize;
        for c in &mut data.ar_coeffs_y[..num_y_pos] {
            *c = ((draw.next() & 0xff) - 128) as i8;
        }
        generate_grain_y(luma, &data);
        let uv = (draw.next() & 1) as usize;
        *plane = uv;
        let num_uv_pos = num_y_pos + (data.num_y_points != 0) as usize;
        for c in &mut data.ar_coeffs_uv[uv][..num_uv_pos] {
            *c = ((draw.next() & 0xff) - 128) as i8;
        }
        if data.num_y_points == 0 {
            data.ar_coeffs_uv[uv][num_uv_pos] = 0;
        }
        fg_data.push(data);
    }
    let kernel = black_box(generate_grain_uv_420 as Kernel);
    let mut grains = vec![[[0i8; GRAIN_WIDTH]; GRAIN_HEIGHT]; SETS];
    for c in 0..calls {
        let s = c % SETS;
        kernel(&mut grains[s], &luma_grains[s], &fg_data[s], planes[s]);
    }
    let mut fold = Fold::new();
    for grain in &grains {
        for row in &grain[..SUB_GRAIN_HEIGHT] {
            for &v in &row[..SUB_GRAIN_WIDTH] {
                fold.add(v as i32);
            }
        }
    }
    fold.shown()
}
