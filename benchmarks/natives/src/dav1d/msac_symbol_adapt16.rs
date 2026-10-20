use std::hint::black_box;

use super::msac::{decode_symbol_adapt, fold_context, msac_init, randomize_cdf, MsacContext, BUF_SIZE};
use super::{Draw, Fold, SETS};

const N_SYMBOLS: usize = 15;

type Kernel = fn(&mut MsacContext, &mut [u16; 16], usize) -> u32;

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut bufs = vec![[0u8; BUF_SIZE]; SETS];
    let mut cdfs = vec![[0u16; 16]; SETS];
    for (buf, cdf) in bufs.iter_mut().zip(cdfs.iter_mut()) {
        for b in buf.iter_mut() {
            *b = draw.next() as u8;
        }
        randomize_cdf(cdf, N_SYMBOLS, &mut draw);
    }
    let mut contexts: Vec<MsacContext> = bufs.iter().map(|buf| msac_init(buf, false)).collect();
    let kernel = black_box(decode_symbol_adapt as Kernel);
    let mut symbols = [0u32; SETS];
    for c in 0..calls {
        let s = c % SETS;
        symbols[s] = kernel(&mut contexts[s], &mut cdfs[s], N_SYMBOLS);
    }
    let mut fold = Fold::new();
    for ((ctx, &symbol), cdf) in contexts.iter().zip(&symbols).zip(&cdfs) {
        fold.add(symbol as i32);
        fold_context(&mut fold, ctx);
        for &p in cdf {
            fold.add(p as i32);
        }
    }
    fold.shown()
}
