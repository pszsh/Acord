typedef unsigned int u32;
typedef int i32;
typedef unsigned long long u64;
typedef long long i64;

static void putc_(char c) { *(volatile unsigned char *)0x10000000 = c; }
static void puts_(const char *s) { while (*s) putc_(*s++); }
static void hex(u32 v) { for (int i = 28; i >= 0; i -= 4) putc_("0123456789abcdef"[(v >> i) & 15]); }

typedef i32 (*fn2)(i32, i32);

#define DECL(n) extern i32 c_##n(i32, i32);
DECL(add) DECL(sub) DECL(mul) DECL(umulhi) DECL(smulhi) DECL(udiv) DECL(sdiv) DECL(urem) DECL(srem)
DECL(shl) DECL(ushr) DECL(sshr) DECL(rotl) DECL(rotr) DECL(shl7) DECL(logic) DECL(cmp) DECL(select)
DECL(narrow) DECL(bits) DECL(loop) DECL(spill) DECL(calls) DECL(slots)
extern i32 c_many(i32, i32, i32, i32, i32, i32, i32, i32, i32, i32, i32);

static u32 rotl32(u32 x, u32 n) { n &= 31; return n ? (x << n) | (x >> (32 - n)) : x; }
static u32 rotr32(u32 x, u32 n) { n &= 31; return n ? (x >> n) | (x << (32 - n)) : x; }

static i32 r_add(i32 a, i32 b) { return (i32)((u32)a + (u32)b); }
static i32 r_sub(i32 a, i32 b) { return (i32)((u32)a - (u32)b); }
static i32 r_mul(i32 a, i32 b) { return (i32)((u32)a * (u32)b); }
static i32 r_umulhi(i32 a, i32 b) { return (i32)(((u64)(u32)a * (u32)b) >> 32); }
static i32 r_smulhi(i32 a, i32 b) { return (i32)(((i64)a * b) >> 32); }
static i32 r_udiv(i32 a, i32 b) { return (i32)((u32)a / (u32)b); }
static i32 r_sdiv(i32 a, i32 b) { return a / b; }
static i32 r_urem(i32 a, i32 b) { return (i32)((u32)a % (u32)b); }
static i32 r_srem(i32 a, i32 b) { return a % b; }
static i32 r_shl(i32 a, i32 b) { return (i32)((u32)a << (b & 31)); }
static i32 r_ushr(i32 a, i32 b) { return (i32)((u32)a >> (b & 31)); }
static i32 r_sshr(i32 a, i32 b) { return a >> (b & 31); }
static i32 r_rotl(i32 a, i32 b) { return (i32)rotl32(a, b); }
static i32 r_rotr(i32 a, i32 b) { return (i32)rotr32(a, b); }
static i32 r_shl7(i32 a, i32 b) { return (i32)((((u32)a << 7) ^ (u32)(b >> 31)) + ((u32)b >> 29)); }
static i32 r_logic(i32 a, i32 b) {
    u32 x = (u32)a, y = (u32)b;
    u32 v4 = (x & y) ^ (x | y);
    u32 v6 = v4 & ~(~y);
    return (i32)(v6 | ~x);
}
static i32 r_cmp(i32 a, i32 b) {
    return (a < b) | (((u32)a < (u32)b) << 1) | ((a == b) << 2) | ((a >= b) << 3);
}
static i32 r_select(i32 a, i32 b) { return (i32)((u32)(a > b ? a : b) + 0x12345678u); }
static i32 r_narrow(i32 a, i32 b) {
    i32 v6 = (i32)(signed char)a + (i32)(unsigned short)b;
    return (i32)(signed char)(unsigned char)((unsigned char)v6 + 100);
}
static i32 r_bits(i32 a, i32 b) {
    u32 x = (u32)a, y = (u32)b;
    u32 c = x ? __builtin_clz(x) : 32;
    u32 t = y ? __builtin_ctz(y) : 32;
    u32 p = __builtin_popcount(x);
    return (i32)(c | (t << 8) | (p << 16));
}
static i32 r_loop(i32 a, i32 b) {
    u32 n = (u32)b & 255, acc = 0;
    for (u32 i = 0; i < n; i++) acc = rotl32(acc ^ (i * (u32)a), 5);
    return (i32)acc;
}
static i32 r_spill(i32 a, i32 b) {
    u32 v0 = a, v1 = b;
    u32 v2 = v0 + v1, v3 = v0 * v2, v4 = v3 ^ v1, v5 = v4 + v2, v6 = v5 * v3, v7 = v6 - v0;
    u32 v8 = v7 ^ v5, v9 = v8 + v4, v10 = v9 * v6, v11 = rotl32(v10, v1), v12 = v11 + v7;
    u32 v13 = v12 ^ v8, v14 = v13 * v9, v15 = v14 - v10, v16 = v15 + v11, v17 = v16 ^ v12;
    u32 v18 = v17 * v13, v19 = v18 + v14, v20 = v19 ^ v15, v21 = v20 + v16, v22 = v21 * v17;
    u32 v23 = v22 + v18, v24 = v23 ^ v19, v25 = v24 + v20;
    u32 v26 = v2 + v3, v27 = v4 + v5, v28 = v6 + v7, v29 = v8 + v9, v30 = v10 + v11, v31 = v12 + v13;
    u32 v32 = v14 + v15, v33 = v16 + v17, v34 = v18 + v19, v35 = v20 + v21, v36 = v22 + v23, v37 = v24 + v25;
    u32 v44 = (v26 ^ v27) + (v28 ^ v29), v45 = (v30 ^ v31) + (v32 ^ v33), v46 = (v34 ^ v35) + (v36 ^ v37);
    return (i32)((v44 ^ v45) + v46);
}
static i32 r_many(i32 a0, i32 a1, i32 a2, i32 a3, i32 a4, i32 a5, i32 a6, i32 a7, i32 a8, i32 a9, i32 a10) {
    u32 v = (u32)a0 * 3 + a1;
    v = v * 5 + a2;
    v = v * 7 + a3;
    v = (v ^ a4) + a5;
    v = v * 11 + a6;
    v = (v ^ a7) + a8;
    v = v * 13 + a9;
    return (i32)(v ^ a10);
}
static i32 r_calls(i32 a, i32 b) {
    i32 l = r_loop(a, b);
    i32 s = r_add(a, b);
    return r_many(a, b, l, s, a, b, l, s, a, b, l) ^ l;
}
static i32 r_slots(i32 a, i32 b) {
    u32 v6 = (u32)a + (u32)b;
    u32 v7 = (unsigned char)b;
    i32 v8 = (short)a;
    return (i32)((((u32)a ^ (u32)b) + v6 + v7) + (u32)v8);
}

static const i32 VALS[] = {0, 1, 2, 3, 7, 31, 32, 33, -1, -2, -7, 100, -100, 0x7fffffff, (i32)0x80000000,
                           0x12345678, (i32)0x9abcdef0, 255, 256, 65535, 65536, (i32)0xdeadbeef, 0x55555555};
#define NV (sizeof(VALS) / sizeof(VALS[0]))

struct pair { const char *name; fn2 got, want; int divides; };
#define P(n, d) {#n, c_##n, r_##n, d}
static const struct pair PAIRS[] = {
    P(add, 0), P(sub, 0), P(mul, 0), P(umulhi, 0), P(smulhi, 0), P(udiv, 1), P(sdiv, 2), P(urem, 1),
    P(srem, 2), P(shl, 0), P(ushr, 0), P(sshr, 0), P(rotl, 0), P(rotr, 0), P(shl7, 0), P(logic, 0),
    P(cmp, 0), P(select, 0), P(narrow, 0), P(bits, 0), P(loop, 0), P(spill, 0), P(calls, 0), P(slots, 0)};

int test_main(void) {
    int bad = 0;
    for (unsigned p = 0; p < sizeof(PAIRS) / sizeof(PAIRS[0]); p++) {
        for (unsigned i = 0; i < NV; i++) {
            for (unsigned j = 0; j < NV; j++) {
                i32 a = VALS[i], b = VALS[j];
                if (PAIRS[p].divides && b == 0) continue;
                if (PAIRS[p].divides == 2 && a == (i32)0x80000000 && b == -1) continue;
                i32 got = PAIRS[p].got(a, b), want = PAIRS[p].want(a, b);
                if (got != want) {
                    if (bad < 40) {
                        puts_(PAIRS[p].name); putc_(' '); hex(a); putc_(' '); hex(b);
                        puts_(" got "); hex(got); puts_(" want "); hex(want); putc_('\n');
                    }
                    bad++;
                }
            }
        }
    }
    i32 m = c_many(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11), mw = r_many(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11);
    if (m != mw) { puts_("many got "); hex(m); puts_(" want "); hex(mw); putc_('\n'); bad++; }
    puts_("mismatches "); hex(bad); putc_('\n');
    return bad > 255 ? 255 : bad;
}
