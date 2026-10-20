use std::hint::black_box;

use super::msac::{decode_symbol_adapt, fold_context, msac_init, randomize_cdf, MsacContext, BUF_SIZE};
use super::{Draw, Fold, SETS};

pub(crate) fn decode_hi_tok(s: &mut MsacContext, cdf: &mut [u16; 16]) -> u32 {
    let mut tok_br = decode_symbol_adapt(s, cdf, 3);
    let mut tok = 3 + tok_br;
    if tok_br == 3 {
        tok_br = decode_symbol_adapt(s, cdf, 3);
        tok = 6 + tok_br;
        if tok_br == 3 {
            tok_br = decode_symbol_adapt(s, cdf, 3);
            tok = 9 + tok_br;
            if tok_br == 3 {
                tok = 12 + decode_symbol_adapt(s, cdf, 3);
            }
        }
    }
    tok
}

type Kernel = fn(&mut MsacContext, &mut [u16; 16]) -> u32;

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut bufs = vec![[0u8; BUF_SIZE]; SETS];
    let mut cdfs = vec![[0u16; 16]; SETS];
    for (buf, cdf) in bufs.iter_mut().zip(cdfs.iter_mut()) {
        for b in buf.iter_mut() {
            *b = draw.next() as u8;
        }
        randomize_cdf(cdf, 3, &mut draw);
    }
    let mut contexts: Vec<MsacContext> = bufs.iter().map(|buf| msac_init(buf, false)).collect();
    let kernel = black_box(decode_hi_tok as Kernel);
    let mut tokens = [0u32; SETS];
    for c in 0..calls {
        let s = c % SETS;
        tokens[s] = kernel(&mut contexts[s], &mut cdfs[s]);
    }
    let mut fold = Fold::new();
    for ((ctx, &token), cdf) in contexts.iter().zip(&tokens).zip(&cdfs) {
        fold.add(token as i32);
        fold_context(&mut fold, ctx);
        for &p in cdf {
            fold.add(p as i32);
        }
    }
    fold.shown()
}
