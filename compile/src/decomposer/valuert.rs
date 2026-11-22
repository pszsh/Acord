use std::cell::RefCell;
use std::rc::Rc;

use acord_core::interp::{builtin_on_values, whole_number};

use super::callrt::{fail_with, hand_back, CallState};
use super::dynrt::{boxed, held, text};
use super::resolve::Kind;
use super::strrt::RtSym;

struct Site {
    name: String,
    args: Vec<Kind>,
    ret: Kind,
}

thread_local! {
    static SITES: RefCell<Vec<Rc<Site>>> = const { RefCell::new(Vec::new()) };
    static KINDS: RefCell<Vec<Kind>> = const { RefCell::new(Vec::new()) };
    static VARIANTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static OBSERVED: RefCell<Vec<Observed>> = const { RefCell::new(Vec::new()) };
}

const OBSERVED_RETURNS: u32 = 16;

#[derive(Default, Clone)]
struct Observed {
    returns: u32,
    kinds: Vec<Kind>,
}

pub(super) fn observed() -> Vec<(String, Vec<Kind>)> {
    let taken = OBSERVED.with(|seen| std::mem::take(&mut *seen.borrow_mut()));
    taken.into_iter().enumerate().filter(|(_, seen)| seen.returns > 0).map(|(code, seen)| (variant_at(code as i64), seen.kinds)).collect()
}

pub(super) fn variant_code(variant: &str) -> i64 {
    VARIANTS.with(|names| {
        let mut names = names.borrow_mut();
        names.iter().position(|n| n == variant).unwrap_or_else(|| {
            names.push(variant.to_string());
            names.len() - 1
        }) as i64
    })
}

fn variant_at(code: i64) -> String {
    VARIANTS.with(|names| names.borrow()[code as usize].clone())
}

pub(super) fn kind_code(kind: Kind) -> i64 {
    KINDS.with(|kinds| {
        let mut kinds = kinds.borrow_mut();
        kinds.iter().position(|k| *k == kind).unwrap_or_else(|| {
            kinds.push(kind);
            kinds.len() - 1
        }) as i64
    })
}

fn kind_at(code: i64) -> Kind {
    KINDS.with(|kinds| kinds.borrow()[code as usize])
}

pub(super) fn site(name: &str, args: &[Kind], ret: Kind) -> i64 {
    SITES.with(|sites| {
        let mut sites = sites.borrow_mut();
        let known = sites.iter().position(|s| s.name == name && s.args == args && s.ret == ret);
        known.unwrap_or_else(|| {
            sites.push(Rc::new(Site { name: name.to_string(), args: args.to_vec(), ret }));
            sites.len() - 1
        }) as i64
    })
}

extern "C" fn value_call(ctx: *mut CallState, site: i64, arg: i64) -> i64 {
    let jit = unsafe { &*(*ctx).jit };
    let site = SITES.with(|sites| Rc::clone(&sites.borrow()[site as usize]));
    let values = site.args.iter().map(|&k| jit.rebuilt(k, arg)).collect();
    let answered = builtin_on_values(&site.name, values)
        .unwrap_or_else(|| Err(format!("{}() is not called on values", site.name)))
        .and_then(|v| {
            jit.marshal_as(&v, site.ret).ok_or_else(|| format!("{}() gave {}, not the {} it was compiled for", site.name, v.display(), site.ret.word()))
        });
    match answered {
        Ok(word) => word as i64,
        Err(e) => {
            fail_with(ctx, e);
            0
        }
    }
}

extern "C" fn box_value(ctx: *mut CallState, kind: i64, word: i64) -> i64 {
    let jit = unsafe { &*(*ctx).jit };
    boxed(jit.rebuilt(kind_at(kind), word))
}

extern "C" fn global(ctx: *mut CallState, kind: i64, ptr: i64, len: i64) -> i64 {
    let (jit, interp) = unsafe { (&*(*ctx).jit, &mut *(*ctx).interp) };
    let (name, kind) = (text(ptr, len), kind_at(kind));
    match interp.ident_value(name).ok().and_then(|v| jit.marshal_as(&v, kind)) {
        Some(word) => word as i64,
        None => {
            hand_back(ctx, format!("{name} is no longer the {} it was compiled for", kind.word()));
            0
        }
    }
}

extern "C" fn seen(ctx: *mut CallState, variant: i64, handle: i64) -> i64 {
    let first = OBSERVED.with(|seen| {
        let mut seen = seen.borrow_mut();
        if seen.len() <= variant as usize {
            seen.resize(variant as usize + 1, Observed::default());
        }
        let at = &mut seen[variant as usize];
        at.returns += 1;
        at.returns <= OBSERVED_RETURNS
    });
    if first {
        let jit = unsafe { &*(*ctx).jit };
        if let Some(kind) = jit.value_kind(held(handle)) {
            OBSERVED.with(|seen| {
                let kinds = &mut seen.borrow_mut()[variant as usize].kinds;
                if !kinds.contains(&kind) {
                    kinds.push(kind);
                }
            });
        }
    }
    0
}

extern "C" fn expected(ctx: *mut CallState, kind: i64, handle: i64, variant: i64) -> i64 {
    let jit = unsafe { &*(*ctx).jit };
    let kind = kind_at(kind);
    match jit.marshal_as(held(handle), kind) {
        Some(word) => word as i64,
        None => {
            refuted(ctx, variant);
            0
        }
    }
}

extern "C" fn refuted(ctx: *mut CallState, variant: i64) -> i64 {
    let jit = unsafe { &*(*ctx).jit };
    let variant = variant_at(variant);
    jit.refute(&variant);
    hand_back(ctx, format!("{variant} gave a kind it was not compiled for"));
    0
}

extern "C" fn box_wide(low: i64, high: i64) -> i64 {
    boxed(whole_number(((high as i128) << 64) | (low as u64 as i128)))
}

pub fn symbols() -> Vec<RtSym> {
    let int = |name: &'static str, ptr: *const u8, int_params: usize| RtSym { name, ptr, int_params, float_params: 0, returns_int: true };
    vec![
        int("acord_value_call", value_call as *const u8, 3),
        int("acord_value_box", box_value as *const u8, 3),
        int("acord_value_wide", box_wide as *const u8, 2),
        int("acord_value_global", global as *const u8, 4),
        int("acord_value_seen", seen as *const u8, 3),
        int("acord_value_expected", expected as *const u8, 4),
        int("acord_value_refuted", refuted as *const u8, 2),
    ]
}
