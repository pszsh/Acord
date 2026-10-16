use std::hint::black_box;

use super::cdef::init_tmp;
use super::{Draw, Fold, SETS};

fn cdef_find_dir(img: &[u8], stride: usize, var: &mut u32) -> i32 {
    let bitdepth_min_8 = 0;
    let mut partial_sum_hv = [[0i32; 8]; 2];
    let mut partial_sum_diag = [[0i32; 15]; 2];
    let mut partial_sum_alt = [[0i32; 11]; 4];
    for y in 0..8 {
        for (x, &p) in img[y * stride..][..8].iter().enumerate() {
            let px = (p as i32 >> bitdepth_min_8) - 128;
            partial_sum_diag[0][y + x] += px;
            partial_sum_alt[0][y + (x >> 1)] += px;
            partial_sum_hv[0][y] += px;
            partial_sum_alt[1][3 + y - (x >> 1)] += px;
            partial_sum_diag[1][7 + y - x] += px;
            partial_sum_alt[2][3 - (y >> 1) + x] += px;
            partial_sum_hv[1][x] += px;
            partial_sum_alt[3][(y >> 1) + x] += px;
        }
    }
    let mut cost = [0u32; 8];
    for n in 0..8 {
        cost[2] += (partial_sum_hv[0][n] * partial_sum_hv[0][n]) as u32;
        cost[6] += (partial_sum_hv[1][n] * partial_sum_hv[1][n]) as u32;
    }
    cost[2] *= 105;
    cost[6] *= 105;
    const DIV_TABLE: [i32; 7] = [840, 420, 280, 210, 168, 140, 120];
    for (n, &d) in DIV_TABLE.iter().enumerate() {
        cost[0] += ((partial_sum_diag[0][n] * partial_sum_diag[0][n]
            + partial_sum_diag[0][14 - n] * partial_sum_diag[0][14 - n])
            * d) as u32;
        cost[4] += ((partial_sum_diag[1][n] * partial_sum_diag[1][n]
            + partial_sum_diag[1][14 - n] * partial_sum_diag[1][14 - n])
            * d) as u32;
    }
    cost[0] += (partial_sum_diag[0][7] * partial_sum_diag[0][7] * 105) as u32;
    cost[4] += (partial_sum_diag[1][7] * partial_sum_diag[1][7] * 105) as u32;
    for (n, alt) in partial_sum_alt.iter().enumerate() {
        let cost = &mut cost[n * 2 + 1];
        for m in 0..5 {
            *cost += (alt[3 + m] * alt[3 + m]) as u32;
        }
        *cost *= 105;
        for m in 0..3 {
            let d = DIV_TABLE[2 * m + 1];
            *cost += ((alt[m] * alt[m] + alt[10 - m] * alt[10 - m]) * d) as u32;
        }
    }
    let mut best_dir = 0;
    let mut best_cost = cost[0];
    for (n, &c) in cost.iter().enumerate().skip(1) {
        if c > best_cost {
            best_cost = c;
            best_dir = n;
        }
    }
    *var = (best_cost - cost[best_dir ^ 4]) >> 10;
    best_dir as i32
}

type Kernel = fn(&[u8], usize, &mut u32) -> i32;

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut blocks = vec![[0u8; 8 * 8]; SETS];
    for block in &mut blocks {
        init_tmp(block, 0xff, &mut draw);
    }
    let kernel = black_box(cdef_find_dir as Kernel);
    let mut dirs = [0i32; SETS];
    let mut vars = [0u32; SETS];
    for c in 0..calls {
        let s = c % SETS;
        dirs[s] = kernel(&blocks[s], 8, &mut vars[s]);
    }
    let mut fold = Fold::new();
    for (&dir, &var) in dirs.iter().zip(&vars) {
        fold.add(dir);
        fold.add(var as i32);
    }
    fold.shown()
}
