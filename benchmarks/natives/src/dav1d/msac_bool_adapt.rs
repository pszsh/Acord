use std::hint::black_box;

use super::msac::{decode_bool, fold_context, msac_init, MsacContext, BUF_SIZE};
use super::{Draw, Fold, SETS};

pub(crate) fn decode_bool_adapt(s: &mut MsacContext, cdf: &mut [u16; 2]) -> u32 {
    let bit = decode_bool(s, cdf[0] as u32);
    if s.allow_update_cdf {
        let count = cdf[1] as u32;
        let rate = 4 + (count >> 4);
        if bit != 0 {
            cdf[0] += (32768 - cdf[0]) >> rate;
        } else {
            cdf[0] -= cdf[0] >> rate;
        }
        cdf[1] = (count + (count < 32) as u32) as u16;
    }
    bit
}

type Kernel = fn(&mut MsacContext, &mut [u16; 2]) -> u32;

pub(crate) fn run(calls: usize) -> Vec<u8> {
    let mut draw = Draw::new();
    let mut bufs = vec![[0u8; BUF_SIZE]; SETS];
    let mut cdfs = [[0u16; 2]; SETS];
    for (buf, cdf) in bufs.iter_mut().zip(cdfs.iter_mut()) {
        for b in buf.iter_mut() {
            *b = draw.next() as u8;
        }
        cdf[0] = (draw.next() % 32767 + 1) as u16;
        cdf[1] = 0;
    }
    let mut contexts: Vec<MsacContext> = bufs.iter().map(|buf| msac_init(buf, false)).collect();
    let kernel = black_box(decode_bool_adapt as Kernel);
    let mut bits = [0u32; SETS];
    for c in 0..calls {
        let s = c % SETS;
        bits[s] = kernel(&mut contexts[s], &mut cdfs[s]);
    }
    let mut fold = Fold::new();
    for ((ctx, &bit), cdf) in contexts.iter().zip(&bits).zip(&cdfs) {
        fold.add(bit as i32);
        fold_context(&mut fold, ctx);
        fold.add(cdf[0] as i32);
        fold.add(cdf[1] as i32);
    }
    fold.shown()
}
