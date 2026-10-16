use std::hint::black_box;

use super::{Draw, Fold, SETS};

const EC_PROB_SHIFT: u32 = 6;
const EC_MIN_PROB: u32 = 4;
const EC_WIN_SIZE: i32 = u64::BITS as i32;

const BUF_SIZE: usize = 128;
const N_SYMBOLS: usize = 15;

pub(crate) struct MsacContext<'a> {
    buf: &'a [u8],
    buf_pos: usize,
    dif: u64,
    rng: u32,
    cnt: i32,
    allow_update_cdf: bool,
}

fn ctx_refill(s: &mut MsacContext) {
    let mut buf_pos = s.buf_pos;
    let mut c = EC_WIN_SIZE - s.cnt - 24;
    let mut dif = s.dif;
    loop {
        if buf_pos >= s.buf.len() {
            dif |= !(!0xffu64 << c);
            break;
        }
        dif |= ((s.buf[buf_pos] ^ 0xff) as u64) << c;
        buf_pos += 1;
        c -= 8;
        if c < 0 {
            break;
        }
    }
    s.dif = dif;
    s.cnt = EC_WIN_SIZE - c - 24;
    s.buf_pos = buf_pos;
}

fn ctx_norm(s: &mut MsacContext, dif: u64, rng: u32) {
    let d = 15 ^ (31 ^ rng.leading_zeros() as i32);
    let cnt = s.cnt;
    assert!(rng <= 65535);
    s.dif = dif << d;
    s.rng = rng << d;
    s.cnt = cnt - d;
    if (cnt as u32) < d as u32 {
        ctx_refill(s);
    }
}

fn msac_decode_symbol_adapt(s: &mut MsacContext, cdf: &mut [u16; 16], n_symbols: usize) -> u32 {
    let c = (s.dif >> (EC_WIN_SIZE - 16)) as u32;
    let r = s.rng >> 8;
    let mut u;
    let (mut v, mut val) = (s.rng, u32::MAX);
    assert!(n_symbols <= 15);
    assert!(cdf[n_symbols] <= 32);
    loop {
        val = val.wrapping_add(1);
        u = v;
        v = r * (cdf[val as usize] >> EC_PROB_SHIFT) as u32;
        v >>= 7 - EC_PROB_SHIFT;
        v += EC_MIN_PROB * (n_symbols as u32 - val);
        if c >= v {
            break;
        }
    }
    assert!(u <= s.rng);
    ctx_norm(s, s.dif - ((v as u64) << (EC_WIN_SIZE - 16)), u - v);
    if s.allow_update_cdf {
        let count = cdf[n_symbols] as u32;
        let rate = 4 + (count >> 4) + (n_symbols > 2) as u32;
        let (below, above) = cdf[..n_symbols].split_at_mut(val as usize);
        for p in below {
            *p += (32768 - *p) >> rate;
        }
        for p in above {
            *p -= *p >> rate;
        }
        cdf[n_symbols] = (count + (count < 32) as u32) as u16;
    }
    val
}

fn msac_init<'a>(data: &'a [u8], disable_cdf_update_flag: bool) -> MsacContext<'a> {
    let mut s = MsacContext { buf: data, buf_pos: 0, dif: 0, rng: 0x8000, cnt: -15, allow_update_cdf: !disable_cdf_update_flag };
    ctx_refill(&mut s);
    s
}

fn randomize_cdf(cdf: &mut [u16; 16], n: usize, draw: &mut Draw) {
    let mut i = 15;
    while i > n {
        cdf[i] = 0;
        i -= 1;
    }
    cdf[i] = 0;
    loop {
        cdf[i - 1] = cdf[i] + (draw.next() % (32768 - cdf[i] as i32 - i as i32)) as u16 + 1;
        i -= 1;
        if i == 0 {
            break;
        }
    }
}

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
    let kernel = black_box(msac_decode_symbol_adapt as Kernel);
    let mut symbols = [0u32; SETS];
    for c in 0..calls {
        let s = c % SETS;
        symbols[s] = kernel(&mut contexts[s], &mut cdfs[s], N_SYMBOLS);
    }
    let mut fold = Fold::new();
    for ((ctx, &symbol), cdf) in contexts.iter().zip(&symbols).zip(&cdfs) {
        fold.add(symbol as i32);
        fold.add(ctx.buf_pos as i32);
        fold.add((ctx.dif >> 32) as i32);
        fold.add((ctx.dif & 0xffffffff) as i32);
        fold.add(ctx.rng as i32);
        fold.add(ctx.cnt);
        for &p in cdf {
            fold.add(p as i32);
        }
    }
    fold.shown()
}
