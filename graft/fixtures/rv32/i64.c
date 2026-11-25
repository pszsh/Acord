typedef unsigned long long u64;
typedef long long i64;
typedef unsigned int u32;

static void putc_(char c) { *(volatile unsigned char *)0x10000000 = c; }
static void puts_(const char *s) { while (*s) putc_(*s++); }
static void hex(u64 v) { for (int i = 60; i >= 0; i -= 4) putc_("0123456789abcdef"[(v >> i) & 15]); }

typedef i64 (*fn2)(i64, i64);

#define DECL(n) extern i64 d_##n(i64, i64);
DECL(add) DECL(sub) DECL(mul) DECL(logic) DECL(shl) DECL(ushr) DECL(sshr) DECL(rotl) DECL(rotr)
DECL(shifts_const) DECL(cmp) DECL(select) DECL(branch) DECL(extend) DECL(minmax) DECL(bits) DECL(loop)
DECL(slots) DECL(calls)
extern i64 d_five(i64, i64, i64, i64, i64);
extern i64 d_split(int, i64, i64, i64, i64);
extern i64 d_split_caller(i64, i64);

static u64 rotl64(u64 x, u64 n) { n &= 63; return n ? (x << n) | (x >> (64 - n)) : x; }
static u64 rotr64(u64 x, u64 n) { n &= 63; return n ? (x >> n) | (x << (64 - n)) : x; }

static i64 r_add(i64 a, i64 b) { return (i64)((u64)a + (u64)b); }
static i64 r_sub(i64 a, i64 b) { return (i64)((u64)a - (u64)b); }
static i64 r_mul(i64 a, i64 b) { return (i64)((u64)a * (u64)b); }
static i64 r_logic(i64 a, i64 b) {
    u64 x = a, y = b;
    u64 v4 = (x & y) ^ (x | y);
    return (i64)((v4 & ~y) | ~x);
}
static i64 r_shl(i64 a, i64 b) { return (i64)((u64)a << (b & 63)); }
static i64 r_ushr(i64 a, i64 b) { return (i64)((u64)a >> (b & 63)); }
static i64 r_sshr(i64 a, i64 b) { return a >> (b & 63); }
static i64 r_rotl(i64 a, i64 b) { return (i64)rotl64(a, b); }
static i64 r_rotr(i64 a, i64 b) { return (i64)rotr64(a, b); }
static i64 r_shifts_const(i64 a, i64 b) { return (i64)((((u64)a << 13) ^ ((u64)b >> 40)) + (u64)(a >> 33)); }
static i64 r_cmp(i64 a, i64 b) {
    u64 x = a, y = b;
    return (a < b) | ((u64)(x < y) << 1) | ((u64)(a == b) << 2) | ((u64)(a >= b) << 3) | ((u64)(x > y) << 36);
}
static i64 r_select(i64 a, i64 b) { return (i64)((u64)(a > b ? a : b) + 0x123456789abcdef0ull); }
static i64 r_branch(i64 a, i64 b) {
    if ((u64)a <= (u64)b) return (i64)((u64)b - (u64)a);
    if (b) return (i64)((u64)a - (u64)b);
    return -7;
}
static i64 r_extend(i64 a, i64 b) {
    i64 v4 = (int)(u32)a;
    i64 v5 = (u32)b;
    i64 v7 = (signed char)(unsigned char)b;
    return (i64)(((u64)v4 + (u64)v5) ^ (u64)v7);
}
static i64 r_minmax(i64 a, i64 b) {
    u64 x = a, y = b;
    u64 smax = a > b ? x : y, umin = x < y ? x : y, smin = a < b ? x : y, umax = x > y ? x : y;
    return (i64)((smax ^ umin) + (smin + umax));
}
static i64 r_bits(i64 a, i64 b) {
    u64 x = a, y = b;
    u64 c = x ? __builtin_clzll(x) : 64;
    u64 t = y ? __builtin_ctzll(y) : 64;
    u64 p = __builtin_popcountll(x);
    return (i64)(c | (t << 8) | (p << 16));
}
static i64 r_loop(i64 a, i64 b) {
    u64 n = (u64)b & 63, acc = 0;
    for (u64 i = 0; i < n; i++) acc = rotl64(acc ^ (i * (u64)a), 7);
    return (i64)acc;
}
static i64 r_slots(i64 a, i64 b) {
    u64 v6 = (u64)a + (u64)b;
    u64 v7 = (u32)b;
    i64 v8 = (signed char)(unsigned char)a;
    return (i64)(((u64)a ^ (u64)b) + v6 + v7 + (u64)v8);
}
static i64 r_five(i64 a0, i64 a1, i64 a2, i64 a3, i64 a4) {
    u64 v = (u64)a0 * 3 + (u64)a1;
    v = (v * 5) ^ (u64)a2;
    v = (v + (u64)a3) * 7;
    return (i64)(v ^ (u64)a4);
}
i64 r_split(int a0, i64 a1, i64 a2, i64 a3, i64 a4) {
    u64 v = (u64)a1 * 3 + (u64)(i64)a0;
    v = (v ^ (u64)a2) + (u64)a3;
    return (i64)((v * 11) ^ (u64)a4);
}
static i64 r_split_caller(i64 a, i64 b) { return r_split((int)(u32)b, a, b, a ^ b, b); }
static i64 d_split_direct(i64 a, i64 b) { return d_split((int)(u32)a, b, a, a ^ b, b - a); }
static i64 r_split_direct(i64 a, i64 b) { return r_split((int)(u32)a, b, a, a ^ b, b - a); }
static i64 r_calls(i64 a, i64 b) {
    i64 l = r_loop(a, b);
    return r_five(a, b, l, r_sub(a, b), a) ^ l;
}

static const i64 VALS[] = {0, 1, 2, 3, 31, 32, 33, 63, 64, 65, -1, -2, -64, 0x7fffffffffffffffll,
                           (i64)0x8000000000000000ull, 0xffffffffll, 0x100000000ll, 0x7fffffffll,
                           (i64)0xffffffff80000000ull, 0x123456789abcdef0ll, (i64)0xdeadbeefcafebabeull,
                           0x5555555555555555ll, 1000000007};
#define NV (sizeof(VALS) / sizeof(VALS[0]))

struct pair { const char *name; fn2 got, want; };
#define P(n) {#n, d_##n, r_##n}
static const struct pair PAIRS[] = {P(add), P(sub), P(mul), P(logic), P(shl), P(ushr), P(sshr), P(rotl), P(rotr),
                                    P(shifts_const), P(cmp), P(select), P(branch), P(extend), P(minmax), P(bits),
                                    P(loop), P(slots), P(calls), P(split_caller), {"split_direct", d_split_direct, r_split_direct}};

int test_main(void) {
    int bad = 0;
    for (unsigned p = 0; p < sizeof(PAIRS) / sizeof(PAIRS[0]); p++) {
        for (unsigned i = 0; i < NV; i++) {
            for (unsigned j = 0; j < NV; j++) {
                i64 a = VALS[i], b = VALS[j];
                i64 got = PAIRS[p].got(a, b), want = PAIRS[p].want(a, b);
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
    i64 f = d_five(1, -2, 3, (i64)0x8000000000000001ull, 5), fw = r_five(1, -2, 3, (i64)0x8000000000000001ull, 5);
    if (f != fw) { puts_("five got "); hex(f); puts_(" want "); hex(fw); putc_('\n'); bad++; }
    puts_("mismatches "); hex((u64)bad); putc_('\n');
    return bad > 255 ? 255 : bad;
}
