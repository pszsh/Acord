use std::path::{Path, PathBuf};
use std::process::Command;

use acord_natives as rust;
use acord_natives_scalar as scalar;

mod c;
mod shape;

pub type Native = fn(usize) -> Vec<u8>;

#[derive(Clone, Copy, PartialEq)]
pub enum Compare {
    Exact,
    Within(f64),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lang {
    C,
    Rust,
    Node,
    CPython,
    PyPy,
}

impl Lang {
    pub fn label(self) -> &'static str {
        match self {
            Lang::C => "c",
            Lang::Rust => "rust",
            Lang::Node => "node",
            Lang::CPython => "cpython",
            Lang::PyPy => "pypy",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Lang::C => "c",
            Lang::Rust => "rs",
            Lang::Node => "js",
            Lang::CPython | Lang::PyPy => "py",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Suite {
    BenchmarksGame,
    Plb2,
}

pub struct Published {
    pub suite: Suite,
    pub small: Option<&'static str>,
    pub full: &'static str,
    pub full_output: Option<&'static str>,
    pub compare: Compare,
    pub seconds: &'static [(Lang, f64)],
}

pub struct Dav1d {
    pub function: &'static str,
    pub full: usize,
    pub c_ns: f64,
    pub neon_ns: f64,
}

pub enum Truth {
    Value(&'static str),
    Published(Published),
    Dav1d(Dav1d),
}

pub struct Program {
    pub name: &'static str,
    pub title: &'static str,
    pub cord: &'static str,
    pub size: usize,
    pub truth: Truth,
    pub compare: Compare,
    pub shape: fn(&str, usize) -> Vec<u8>,
    pub natives: &'static [(&'static str, Native)],
}

macro_rules! euler {
    ($name:ident, $title:literal, $value:literal) => {
        Program {
            name: stringify!($name),
            title: $title,
            cord: include_str!(concat!("../programs/", stringify!($name), ".cord")),
            size: 0,
            truth: Truth::Value($value),
            compare: Compare::Exact,
            shape: shape::shown,
            natives: &[
                ("rust i64", rust::euler::as_i64::$name),
                ("rust f64", rust::euler::as_f64::$name),
                ("rust i64 scalar", scalar::euler::as_i64::$name),
                ("rust f64 scalar", scalar::euler::as_f64::$name),
            ],
        }
    };
}

macro_rules! dav1d {
    ($name:ident, $function:literal, $size:literal, $full:literal, $c_ns:literal, $neon_ns:literal) => {
        Program {
            name: stringify!($name),
            title: $function,
            cord: include_str!(concat!("../programs/", stringify!($name), ".cord")),
            size: $size,
            truth: Truth::Dav1d(Dav1d { function: $function, full: $full, c_ns: $c_ns, neon_ns: $neon_ns }),
            compare: Compare::Exact,
            shape: shape::checksum,
            natives: &[("c", c::$name), ("rust", rust::dav1d::$name), ("rust scalar", scalar::dav1d::$name)],
        }
    };
}

macro_rules! reference {
    ($name:ident, $title:literal, $size:literal, $shape:expr, $compare:expr, $published:expr) => {
        Program {
            name: stringify!($name),
            title: $title,
            cord: include_str!(concat!("../programs/", stringify!($name), ".cord")),
            size: $size,
            truth: Truth::Published($published),
            compare: $compare,
            shape: $shape,
            natives: &[("rust", rust::reference::$name), ("rust scalar", scalar::reference::$name)],
        }
    };
}

pub const PROGRAMS: [Program; 55] = [
    euler!(fib, "fib(30)", "832040"),
    euler!(primes, "count_primes(<50k)", "5133"),
    euler!(euler3, "euler 3: largest prime factor of 600851475143", "6857"),
    euler!(palindrome_arith, "palindrome by digit arithmetic -- NOT euler 4's method", "906609"),
    euler!(euler4, "euler 4: largest HEX palindrome of two 3-digit numbers, by text", "961198"),
    euler!(euler7, "euler 7: the 10001st prime", "104743"),
    euler!(euler14, "euler 14: longest collatz chain under 100000", "77031"),
    euler!(euler14_recursive, "euler 14: longest collatz chain under 100000, the chain as recursion", "77031"),
    reference!(
        nbody,
        "n-body",
        50000,
        shape::nbody_output,
        Compare::Exact,
        Published {
            suite: Suite::BenchmarksGame,
            small: Some("1000"),
            full: "50000000",
            full_output: Some("-0.169075164\n-0.169059907\n"),
            compare: Compare::Within(1.0e-8),
            seconds: &[(Lang::C, 5.534), (Lang::Rust, 5.514), (Lang::Node, 9.621), (Lang::CPython, 528.159)],
        }
    ),
    reference!(
        spectralnorm,
        "spectral-norm",
        200,
        shape::spectralnorm_output,
        Compare::Exact,
        Published {
            suite: Suite::BenchmarksGame,
            small: Some("100"),
            full: "5500",
            full_output: Some("1.274224153\n"),
            compare: Compare::Exact,
            seconds: &[(Lang::C, 5.402), (Lang::Node, 6.527), (Lang::CPython, 385.071)],
        }
    ),
    reference!(
        fannkuchredux,
        "fannkuch-redux",
        9,
        shape::fannkuchredux_output,
        Compare::Exact,
        Published {
            suite: Suite::BenchmarksGame,
            small: Some("7"),
            full: "12",
            full_output: Some("3968050\nPfannkuchen(12) = 65\n"),
            compare: Compare::Exact,
            seconds: &[(Lang::C, 39.328), (Lang::Node, 58.303), (Lang::CPython, 2455.594)],
        }
    ),
    reference!(
        mandelbrot,
        "mandelbrot",
        400,
        shape::mandelbrot_output,
        Compare::Exact,
        Published {
            suite: Suite::BenchmarksGame,
            small: Some("200"),
            full: "16000",
            full_output: None,
            compare: Compare::Exact,
            seconds: &[(Lang::C, 25.164), (Lang::Node, 70.381), (Lang::CPython, 1575.803)],
        }
    ),
    reference!(
        fasta,
        "fasta",
        25000,
        shape::shown,
        Compare::Exact,
        Published {
            suite: Suite::BenchmarksGame,
            small: Some("1000"),
            full: "25000000",
            full_output: None,
            compare: Compare::Exact,
            seconds: &[(Lang::C, 8.271), (Lang::Rust, 4.451), (Lang::Node, 19.140), (Lang::CPython, 153.096)],
        }
    ),
    reference!(
        binarytrees,
        "binary-trees",
        12,
        shape::binarytrees_output,
        Compare::Exact,
        Published {
            suite: Suite::BenchmarksGame,
            small: Some("10"),
            full: "21",
            full_output: None,
            compare: Compare::Exact,
            seconds: &[(Lang::C, 21.206), (Lang::CPython, 100.416)],
        }
    ),
    reference!(
        matmul,
        "matmul",
        100,
        shape::matmul_output,
        Compare::Within(1.0e-6),
        Published {
            suite: Suite::Plb2,
            small: None,
            full: "1500",
            full_output: None,
            compare: Compare::Within(1.0e-6),
            seconds: &[(Lang::C, 0.54), (Lang::Rust, 0.56), (Lang::Node, 2.88), (Lang::PyPy, 4.89), (Lang::CPython, 117.81)],
        }
    ),
    dav1d!(avg, "avg_w16_8bpc", 100000, 100000000, 23.1, 5.2),
    dav1d!(w_avg, "w_avg_w16_8bpc", 100000, 100000000, 34.7, 7.8),
    dav1d!(mask, "mask_w16_8bpc", 100000, 100000000, 43.4, 10.6),
    dav1d!(mc_8tap, "mc_8tap_regular_w16_hv_8bpc", 20000, 20000000, 200.4, 51.9),
    dav1d!(mc_bilinear, "mc_bilinear_w16_hv_8bpc", 100000, 100000000, 42.9, 9.8),
    dav1d!(warp, "warp_8x8_8bpc", 20000, 20000000, 225.2, 44.8),
    dav1d!(emu_edge, "emu_edge_w16_8bpc", 50000, 50000000, 103.5, 16.2),
    dav1d!(ipred_dc, "intra_pred_dc_w8_8bpc", 100000, 200000000, 6.1, 2.5),
    dav1d!(ipred_paeth, "intra_pred_paeth_w8_8bpc", 100000, 100000000, 22.7, 5.8),
    dav1d!(ipred_smooth, "intra_pred_smooth_w8_8bpc", 100000, 50000000, 40.6, 3.2),
    dav1d!(ipred_z1, "intra_pred_z1_w8_8bpc", 50000, 50000000, 56.7, 9.4),
    dav1d!(ipred_filter, "intra_pred_filter_w8_8bpc", 50000, 50000000, 50.3, 11.7),
    dav1d!(itx_dct_dct_8x8, "inv_txfm_add_8x8_dct_dct_1_8bpc", 20000, 10000000, 142.5, 13.6),
    dav1d!(itx_adst_adst_4x4, "inv_txfm_add_4x4_adst_adst_1_8bpc", 100000, 50000000, 33.0, 3.4),
    dav1d!(lpf_h_sb_y, "lpf_h_sb_y_w16_8bpc", 10000, 5000000, 257.9, 123.1),
    dav1d!(cdef_dir, "cdef_dir_8bpc", 50000, 20000000, 84.1, 18.3),
    dav1d!(cdef_filter_8x8, "cdef_filter_8x8_11_8bpc", 10000, 5000000, 426.7, 58.8),
    dav1d!(wiener_7tap, "wiener_7tap_8bpc", 200, 100000, 11949.8, 4480.3),
    dav1d!(msac_symbol_adapt16, "msac_decode_symbol_adapt16", 100000, 200000000, 8.0, 4.9),
    dav1d!(gen_grain_y_ar3, "gen_grain_y_ar3_8bpc", 64, 20000, 55281.6, 13160.5),
    dav1d!(blend, "blend_w16_8bpc", 200000, 100000000, 10.1, 6.6),
    dav1d!(blend_h, "blend_h_w16_8bpc", 300000, 150000000, 6.2, 3.8),
    dav1d!(w_mask_420, "w_mask_420_w16_8bpc", 30000, 15000000, 84.3, 19.6),
    dav1d!(ipred_z2, "intra_pred_z2_w8_8bpc", 30000, 15000000, 73.5, 13.3),
    dav1d!(ipred_z3, "intra_pred_z3_w8_8bpc", 30000, 15000000, 68.6, 16.1),
    dav1d!(ipred_cfl, "cfl_pred_cfl_w8_8bpc", 100000, 50000000, 20.5, 5.6),
    dav1d!(cfl_ac_420, "cfl_ac_420_w16_8bpc", 20000, 10000000, 116.3, 7.6),
    dav1d!(pal_pred, "pal_pred_w16_8bpc", 50000, 25000000, 46.1, 2.9),
    dav1d!(itx_dct_dct_16x16, "inv_txfm_add_16x16_dct_dct_2_8bpc", 5000, 2000000, 621.8, 72.7),
    dav1d!(itx_wht_wht_4x4, "inv_txfm_add_4x4_wht_wht_1_8bpc", 200000, 100000000, 10.0, 2.4),
    dav1d!(lpf_v_sb_uv, "lpf_v_sb_uv_w6_8bpc", 20000, 10000000, 123.5, 23.2),
    dav1d!(sgr_5x5, "sgr_5x5_8bpc", 128, 64000, 18780.4, 10345.0),
    dav1d!(fgy_32x32xn, "fgy_32x32xn_8bpc", 2000, 1000000, 1313.8, 570.4),
    dav1d!(fguv_32x32xn_420, "fguv_32x32xn_8bpc_420_csfl0", 4000, 2000000, 745.5, 165.9),
    dav1d!(gen_grain_uv_ar3_420, "gen_grain_uv_ar3_8bpc_420", 128, 80000, 14418.5, 3066.7),
    dav1d!(msac_bool_adapt, "msac_decode_bool_adapt", 1000000, 500000000, 2.2, 2.5),
    dav1d!(msac_hi_tok, "msac_decode_hi_tok", 200000, 100000000, 14.9, 14.0),
    dav1d!(splat_mv, "splat_mv_w16", 50000, 20000000, 55.7, 16.7),
    dav1d!(save_tmvs, "save_tmvs", 500, 200000, 5219.9, 1549.2),
    dav1d!(load_tmvs, "load_tmvs", 128, 25000, 14022.7, 12603.6),
];

pub fn dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

pub fn runtimes() -> PathBuf {
    dir().join("runtimes")
}

impl Program {
    pub fn heading(&self) -> String {
        match self.truth {
            Truth::Value(_) => self.title.to_string(),
            Truth::Published(_) | Truth::Dav1d(_) => format!("{} {}", self.title, self.size),
        }
    }

    pub fn at_size(&self) -> String {
        match self.truth {
            Truth::Value(_) => self.cord.to_string(),
            Truth::Published(_) | Truth::Dav1d(_) => {
                let (body, _) = self.cord.trim_end().rsplit_once('\n').expect("a program ends in its eval line");
                format!("{body}\n/= {}({})\n", self.name, self.size)
            }
        }
    }

    pub fn source_dir(&self) -> PathBuf {
        match self.truth {
            Truth::Dav1d(_) => dir().join("dav1d").join(self.name),
            Truth::Value(_) | Truth::Published(_) => dir().join("reference").join(self.name),
        }
    }

    pub fn source(&self, lang: Lang) -> PathBuf {
        self.source_dir().join(format!("{}.{}", self.name, lang.extension()))
    }

    pub fn c_sources(&self) -> Vec<PathBuf> {
        let mut sources = vec![self.source(Lang::C)];
        if let Truth::Dav1d(_) = self.truth {
            let mut shared: Vec<PathBuf> = std::fs::read_dir(dir().join("dav1d"))
                .expect("the dav1d sources are listed")
                .map(|entry| entry.expect("a directory entry reads").path())
                .filter(|path| path.extension().is_some_and(|extension| extension == "c"))
                .collect();
            shared.sort();
            sources.extend(shared);
        }
        sources
    }

    pub fn published_output(&self) -> Vec<u8> {
        std::fs::read(self.source_dir().join("output.txt")).expect("the published output reads")
    }

    pub fn truth_at_size(&self, scratch: &Path) -> Vec<u8> {
        match self.truth {
            Truth::Value(value) => value.as_bytes().to_vec(),
            Truth::Published(_) | Truth::Dav1d(_) => {
                let exe = scratch.join(format!("{}-c", self.name));
                let built = Command::new("clang")
                    .args(["-O2", "-I"])
                    .arg(self.source_dir().join("shim"))
                    .args(self.c_sources())
                    .arg("-o")
                    .arg(&exe)
                    .arg("-lm")
                    .output()
                    .expect("clang starts");
                assert!(built.status.success(), "{}: {}", self.name, String::from_utf8_lossy(&built.stderr));
                let ran = Command::new(&exe).arg(self.size.to_string()).output().expect("the C program runs");
                assert!(ran.status.success(), "the C {} fails", self.name);
                ran.stdout
            }
        }
    }
}

pub fn same(compare: Compare, got: &[u8], wanted: &[u8]) -> bool {
    match compare {
        Compare::Exact => got == wanted,
        Compare::Within(tolerance) => {
            let got = String::from_utf8_lossy(got);
            let wanted = String::from_utf8_lossy(wanted);
            let got: Vec<&str> = got.split_whitespace().collect();
            let wanted: Vec<&str> = wanted.split_whitespace().collect();
            got.len() == wanted.len()
                && got.iter().zip(&wanted).all(|(a, b)| match (a.parse::<f64>(), b.parse::<f64>()) {
                    (Ok(a), Ok(b)) => (a - b).abs() <= tolerance,
                    _ => a == b,
                })
        }
    }
}

pub fn summary(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    match text.trim_end().lines().count() {
        0 | 1 if output.len() <= 40 => text.trim_end().to_string(),
        _ => format!("{} bytes", output.len()),
    }
}

pub fn load() -> String {
    let out = Command::new("sysctl").args(["-n", "vm.loadavg"]).output().expect("sysctl runs");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}
