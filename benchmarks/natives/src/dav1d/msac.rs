use super::{Draw, Fold};

pub(crate) const EC_PROB_SHIFT: u32 = 6;
pub(crate) const EC_MIN_PROB: u32 = 4;
pub(crate) const EC_WIN_SIZE: i32 = u64::BITS as i32;

pub(crate) const BUF_SIZE: usize = 128;

pub(crate) struct MsacContext<'a> {
    buf: &'a [u8],
    buf_pos: usize,
    pub(crate) dif: u64,
    pub(crate) rng: u32,
    cnt: i32,
    pub(crate) allow_update_cdf: bool,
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

pub(crate) fn ctx_norm(s: &mut MsacContext, dif: u64, rng: u32) {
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

pub(crate) fn decode_bool(s: &mut MsacContext, f: u32) -> u32 {
    let r = s.rng;
    let mut dif = s.dif;
    assert!(dif >> (EC_WIN_SIZE - 16) < r as u64);
    let mut v = (((r >> 8) * (f >> EC_PROB_SHIFT)) >> (7 - EC_PROB_SHIFT)) + EC_MIN_PROB;
    let vw = (v as u64) << (EC_WIN_SIZE - 16);
    let ret = (dif >= vw) as u32;
    dif -= ret as u64 * vw;
    v = v.wrapping_add(ret.wrapping_mul(r.wrapping_sub(2 * v)));
    ctx_norm(s, dif, v);
    (ret == 0) as u32
}

pub(crate) fn decode_symbol_adapt(s: &mut MsacContext, cdf: &mut [u16; 16], n_symbols: usize) -> u32 {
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

pub(crate) fn msac_init(data: &[u8], disable_cdf_update_flag: bool) -> MsacContext<'_> {
    let mut s = MsacContext { buf: data, buf_pos: 0, dif: 0, rng: 0x8000, cnt: -15, allow_update_cdf: !disable_cdf_update_flag };
    ctx_refill(&mut s);
    s
}

pub(crate) fn randomize_cdf(cdf: &mut [u16; 16], n: usize, draw: &mut Draw) {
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

pub(crate) fn fold_context(fold: &mut Fold, ctx: &MsacContext) {
    fold.add(ctx.buf_pos as i32);
    fold.add((ctx.dif >> 32) as i32);
    fold.add((ctx.dif & 0xffffffff) as i32);
    fold.add(ctx.rng as i32);
    fold.add(ctx.cnt);
}
