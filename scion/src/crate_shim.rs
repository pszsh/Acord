use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

use acord_core::interp::{Expr, Stmt};

use super::foreign::ForeignAbi;

pub fn shim_cargo(cargo: impl AsRef<OsStr>, dir: &Path) -> Command {
    let mut command = Command::new(cargo);
    command.current_dir(dir).env_remove("CARGO_TARGET_DIR").env_remove("RUSTUP_TOOLCHAIN");
    command
}

pub fn shim_rustc() -> Command {
    let mut command = Command::new("rustc");
    command.arg("+nightly").env_remove("RUSTUP_TOOLCHAIN");
    command
}

pub const ABI_SIZE: u32 = 40;
pub const ABI_ALIGN_SHIFT: u8 = 3;
pub const ABI_OFF_TAG: i32 = 0;
pub const ABI_OFF_NUM: i32 = 8;
pub const ABI_OFF_PTR: i32 = 16;
pub const ABI_OFF_LEN: i32 = 24;
pub const ABI_OFF_HANDLE: i32 = 32;

pub const ABI_PRELUDE: &str = r#"#![allow(dead_code)]

#[repr(C)]
pub struct Abi {
    pub tag: u8,
    pub num: f64,
    pub ptr: *const u8,
    pub len: usize,
    pub handle: u64,
}

impl Abi {
    #[inline]
    pub fn void() -> Abi { Abi { tag: 0, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: 0 } }
    #[inline]
    pub fn unit() -> Abi { Abi { tag: 6, num: 0.0, ptr: std::ptr::null(), len: 0, handle: 0 } }
    #[inline]
    pub fn num(n: f64) -> Abi { Abi { tag: 1, num: n, ptr: std::ptr::null(), len: 0, handle: 0 } }
    #[inline]
    pub fn boolean(b: bool) -> Abi { Abi { tag: 2, num: if b { 1.0 } else { 0.0 }, ptr: std::ptr::null(), len: 0, handle: 0 } }
}

pub trait IntoAbi { fn into_abi(self) -> Abi; }
impl IntoAbi for f64 { #[inline] fn into_abi(self) -> Abi { Abi::num(self) } }
impl IntoAbi for f32 { #[inline] fn into_abi(self) -> Abi { Abi::num(self as f64) } }
impl IntoAbi for bool { #[inline] fn into_abi(self) -> Abi { Abi::boolean(self) } }
impl IntoAbi for () { #[inline] fn into_abi(self) -> Abi { Abi::unit() } }

pub trait FromAbi { fn from_abi(a: &Abi) -> Self; }
impl FromAbi for f64 { #[inline] fn from_abi(a: &Abi) -> f64 { a.num } }
impl FromAbi for f32 { #[inline] fn from_abi(a: &Abi) -> f32 { a.num as f32 } }
impl FromAbi for bool { #[inline] fn from_abi(a: &Abi) -> bool { a.num != 0.0 } }

macro_rules! acord_int_abi {
    ($($t:ty),*) => {
        $(
            impl IntoAbi for $t {
                #[inline]
                fn into_abi(self) -> Abi {
                    let n = self as f64;
                    match n.abs() <= 9007199254740992.0 && n as i128 == self as i128 {
                        true => Abi::num(n),
                        false => acord_err_abi(format!("{self} is past the whole numbers a number holds exactly")),
                    }
                }
            }
            impl FromAbi for $t {
                #[inline]
                fn from_abi(a: &Abi) -> $t {
                    let n = a.num;
                    match n.fract() == 0.0 && (n as $t) as i128 == n as i128 {
                        true => n as $t,
                        false => panic!("{n} is not a whole number a {} holds", stringify!($t)),
                    }
                }
            }
        )*
    };
}
acord_int_abi!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);

fn acord_seq_abi(items: Vec<Abi>) -> Abi {
    SEQBUF.with(|b| {
        let mut b = b.borrow_mut();
        b.push(items);
        let v = b.last().unwrap();
        Abi { tag: 7, num: f64::NAN, ptr: v.as_ptr() as *const u8, len: v.len(), handle: 0 }
    })
}

fn acord_seq_parts(a: &Abi) -> &[Abi] {
    if a.tag != 7 || a.ptr.is_null() || a.len == 0 {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(a.ptr as *const Abi, a.len) }
}

impl<T: IntoAbi> IntoAbi for Vec<T> {
    #[inline]
    fn into_abi(self) -> Abi {
        acord_seq_abi(self.into_iter().map(IntoAbi::into_abi).collect())
    }
}
impl<T: FromAbi> FromAbi for Vec<T> {
    #[inline]
    fn from_abi(a: &Abi) -> Vec<T> {
        acord_seq_parts(a).iter().map(T::from_abi).collect()
    }
}
impl<T: IntoAbi, const N: usize> IntoAbi for [T; N] {
    #[inline]
    fn into_abi(self) -> Abi {
        acord_seq_abi(self.into_iter().map(IntoAbi::into_abi).collect())
    }
}
impl<T: FromAbi, const N: usize> FromAbi for [T; N] {
    #[inline]
    fn from_abi(a: &Abi) -> [T; N] {
        let parts = acord_seq_parts(a);
        assert!(parts.len() == N, "an array of {} items was passed where {N} are taken", parts.len());
        std::array::from_fn(|at| T::from_abi(&parts[at]))
    }
}
impl<T: IntoAbi + Clone> IntoAbi for &[T] {
    #[inline]
    fn into_abi(self) -> Abi {
        acord_seq_abi(self.iter().cloned().map(IntoAbi::into_abi).collect())
    }
}
impl<T: IntoAbi> IntoAbi for Option<T> {
    #[inline]
    fn into_abi(self) -> Abi {
        match self {
            Some(v) => acord_seq_abi(vec![v.into_abi()]),
            None => acord_seq_abi(Vec::new()),
        }
    }
}
impl<T: FromAbi> FromAbi for Option<T> {
    #[inline]
    fn from_abi(a: &Abi) -> Option<T> {
        acord_seq_parts(a).first().map(T::from_abi)
    }
}
impl<T: IntoAbi, E: std::fmt::Debug> IntoAbi for Result<T, E> {
    #[inline]
    fn into_abi(self) -> Abi {
        match self {
            Ok(v) => v.into_abi(),
            Err(e) => acord_err_abi(format!("{:?}", e)),
        }
    }
}

fn acord_str_abi(s: String) -> Abi {
    STRBUF.with(|b| {
        let mut b = b.borrow_mut();
        b.push(s);
        let s = b.last().unwrap();
        Abi { tag: 3, num: f64::NAN, ptr: s.as_ptr(), len: s.len(), handle: 0 }
    })
}

fn acord_err_abi(msg: String) -> Abi {
    let mut a = acord_str_abi(msg);
    a.tag = 8;
    a
}

fn acord_flat_number(a: Abi, err: *mut Abi) -> f64 {
    match a.tag {
        8 => {
            unsafe { std::ptr::write(err, a); }
            f64::NAN
        }
        _ => a.num,
    }
}

fn acord_flat_text(a: Abi, out_len: *mut usize, err: *mut Abi) -> *const u8 {
    match a.tag {
        8 => {
            unsafe { std::ptr::write(err, a); *out_len = 0; }
            std::ptr::null()
        }
        _ => {
            unsafe { *out_len = a.len; }
            a.ptr
        }
    }
}

fn acord_flat_numbers(a: Abi, out_len: *mut usize, err: *mut Abi) -> *const u8 {
    if a.tag == 8 {
        unsafe { std::ptr::write(err, a); *out_len = 0; }
        return std::ptr::null();
    }
    if let Some(cell) = acord_seq_parts(&a).iter().find(|cell| cell.tag == 8) {
        unsafe { std::ptr::write(err, acord_err_abi(<String as FromAbi>::from_abi(cell))); *out_len = 0; }
        return std::ptr::null();
    }
    let floats: Vec<f64> = acord_seq_parts(&a).iter().map(|cell| cell.num).collect();
    FLOATBUF.with(|b| {
        let mut b = b.borrow_mut();
        b.push(floats);
        let held = b.last().unwrap();
        unsafe { *out_len = held.len(); }
        held.as_ptr() as *const u8
    })
}

fn acord_panic_text(payload: Box<dyn std::any::Any + Send>) -> String {
    match payload.downcast::<String>() {
        Ok(s) => *s,
        Err(payload) => match payload.downcast::<&'static str>() {
            Ok(s) => s.to_string(),
            Err(_) => "Box<dyn Any>".to_string(),
        },
    }
}

impl IntoAbi for String {
    #[inline]
    fn into_abi(self) -> Abi { acord_str_abi(self) }
}
impl FromAbi for String {
    #[inline]
    fn from_abi(a: &Abi) -> String {
        if a.ptr.is_null() || a.len == 0 {
            return String::new();
        }
        let bytes = unsafe { std::slice::from_raw_parts(a.ptr, a.len) };
        String::from_utf8_lossy(bytes).into_owned()
    }
}

impl Abi {
    #[inline]
    pub fn handle(h: u64) -> Abi { Abi { tag: 4, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: h } }
}

thread_local! {
    static OBJECTS: std::cell::RefCell<Vec<Option<(AcordHeld, &'static str, Option<AcordShower>, Option<AcordFields>)>>> =
        const { std::cell::RefCell::new(Vec::new()) };
    static SEQBUF: std::cell::RefCell<Vec<Vec<Abi>>> = const { std::cell::RefCell::new(Vec::new()) };
    static FLOATBUF: std::cell::RefCell<Vec<Vec<f64>>> = const { std::cell::RefCell::new(Vec::new()) };
    static STRBUF: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[no_mangle]
pub extern "C" fn acord__obj_reset() {
    OBJECTS.with(|o| o.borrow_mut().iter_mut().for_each(|held| *held = None));
}

#[no_mangle]
pub extern "C" fn acord__call_reset() {
    SEQBUF.with(|r| r.borrow_mut().clear());
    FLOATBUF.with(|r| r.borrow_mut().clear());
}

#[no_mangle]
pub extern "C" fn acord__strbuf_reset() {
    STRBUF.with(|s| s.borrow_mut().clear());
}

pub type AcordHeld = std::rc::Rc<std::cell::RefCell<Box<dyn std::any::Any>>>;

pub type AcordShower = fn(&dyn std::any::Any) -> String;

pub type AcordFields = fn(&dyn std::any::Any, &str) -> Option<Abi>;

pub fn acord_debug_probe_of<T>(_: &T) -> AcordDebugProbe<T> {
    AcordDebugProbe(std::marker::PhantomData)
}

pub trait AcordFieldsOf {
    fn field(&self, name: &str) -> Option<Abi>;
}

pub struct AcordFieldsProbe<T>(pub std::marker::PhantomData<T>);

pub fn acord_fields_probe_of<T>(_: &T) -> AcordFieldsProbe<T> {
    AcordFieldsProbe(std::marker::PhantomData)
}

pub struct AcordCloneProbe<'a, T>(pub &'a T);

pub trait AcordCloned {
    type Copied;
    fn cloned(&self) -> Option<Self::Copied>;
}

impl<T: Clone> AcordCloned for AcordCloneProbe<'_, T> {
    type Copied = T;
    fn cloned(&self) -> Option<T> {
        Some(self.0.clone())
    }
}

pub trait AcordUncloned {
    type Copied;
    fn cloned(&self) -> Option<Self::Copied>;
}

impl<T> AcordUncloned for &AcordCloneProbe<'_, T> {
    type Copied = T;
    fn cloned(&self) -> Option<T> {
        None
    }
}

pub trait AcordHasFields {
    fn fields(&self) -> Option<AcordFields>;
}

impl<T: AcordFieldsOf + 'static> AcordHasFields for AcordFieldsProbe<T> {
    fn fields(&self) -> Option<AcordFields> {
        Some(|any, name| any.downcast_ref::<T>()?.field(name))
    }
}

pub trait AcordNoFields {
    fn fields(&self) -> Option<AcordFields>;
}

impl<T> AcordNoFields for &AcordFieldsProbe<T> {
    fn fields(&self) -> Option<AcordFields> {
        None
    }
}

pub struct AcordDebugProbe<T>(pub std::marker::PhantomData<T>);

pub trait AcordShown {
    fn shower(&self) -> Option<AcordShower>;
}

impl<T: std::any::Any + std::fmt::Debug> AcordShown for AcordDebugProbe<T> {
    fn shower(&self) -> Option<AcordShower> {
        Some(|any| format!("{:?}", any.downcast_ref::<T>().expect("a shown object keeps its type")))
    }
}

pub trait AcordUnshown {
    fn shower(&self) -> Option<AcordShower>;
}

impl<T> AcordUnshown for &AcordDebugProbe<T> {
    fn shower(&self) -> Option<AcordShower> {
        None
    }
}

pub struct AcordDisplayProbe<'a, T>(pub &'a T);

pub trait AcordTold {
    fn told(&self) -> String;
}

impl<T: std::fmt::Display> AcordTold for AcordDisplayProbe<'_, T> {
    fn told(&self) -> String {
        self.0.to_string()
    }
}

pub trait AcordDebugTold {
    fn told(&self) -> String;
}

impl<T: std::fmt::Debug> AcordDebugTold for &AcordDisplayProbe<'_, T> {
    fn told(&self) -> String {
        format!("{:?}", self.0)
    }
}

fn acord_obj_store(o: Box<dyn std::any::Any>, ty: &'static str) -> u64 {
    acord_obj_store_shown(o, ty, None, None)
}

fn acord_obj_store_shown(o: Box<dyn std::any::Any>, ty: &'static str, shower: Option<AcordShower>, fields: Option<AcordFields>) -> u64 {
    OBJECTS.with(|t| {
        let mut t = t.borrow_mut();
        t.push(Some((std::rc::Rc::new(std::cell::RefCell::new(o)), ty, shower, fields)));
        (t.len() - 1) as u64
    })
}

fn acord_obj_held(a: &Abi) -> AcordHeld {
    if a.tag != 4 {
        panic!("a crate function was given something that is not one of its objects");
    }
    acord_obj_at(a.handle)
}

fn acord_obj_at(handle: u64) -> AcordHeld {
    OBJECTS
        .with(|t| t.borrow().get(handle as usize).and_then(|held| held.as_ref()).map(|(o, _, _, _)| o.clone()))
        .expect("this crate object is no longer held")
}

fn acord_flat_handle(a: Abi, err: *mut Abi) -> i64 {
    match a.tag {
        8 => {
            unsafe { std::ptr::write(err, a); }
            0
        }
        _ => a.handle as i64,
    }
}

fn acord_obj_lent(held: &AcordHeld) -> std::cell::Ref<'_, Box<dyn std::any::Any>> {
    held.try_borrow().expect("this crate object is already lent out to change")
}

fn acord_obj_lent_mut(held: &AcordHeld) -> std::cell::RefMut<'_, Box<dyn std::any::Any>> {
    held.try_borrow_mut().expect("this crate object is already lent out")
}

fn acord_obj_ref<'a, T: std::any::Any>(o: &'a std::cell::Ref<'_, Box<dyn std::any::Any>>) -> &'a T {
    let any: &dyn std::any::Any = &***o;
    any.downcast_ref::<T>().expect("this crate object is not of the type the function takes")
}

fn acord_obj_ref_like<'a, T: std::any::Any>(o: &'a std::cell::Ref<'_, Box<dyn std::any::Any>>, _made_by: impl FnOnce() -> T) -> &'a T {
    acord_obj_ref(o)
}

fn acord_obj_ref_ok_like<'a, T: std::any::Any, E>(o: &'a std::cell::Ref<'_, Box<dyn std::any::Any>>, _made_by: impl FnOnce() -> Result<T, E>) -> &'a T {
    acord_obj_ref(o)
}

fn acord_obj_mut<'a, T: std::any::Any>(o: &'a mut std::cell::RefMut<'_, Box<dyn std::any::Any>>) -> &'a mut T {
    let any: &mut dyn std::any::Any = &mut ***o;
    any.downcast_mut::<T>().expect("this crate object is not of the type the function takes")
}

fn acord_obj_take<T: std::any::Any>(held: &AcordHeld) -> Result<T, String> {
    let mut lent = held.try_borrow_mut().map_err(|_| "this crate object is lent out, so it cannot be moved".to_string())?;
    let taken = std::mem::replace(&mut *lent, Box::new(AcordMoved));
    match taken.downcast::<T>() {
        Ok(object) => Ok(*object),
        Err(other) => {
            let moved = other.is::<AcordMoved>();
            *lent = other;
            Err(match moved {
                true => "this crate object was moved into an earlier call".to_string(),
                false => "this crate object is not of the type the function takes".to_string(),
            })
        }
    }
}

fn acord_obj_restore<T: std::any::Any>(held: &AcordHeld, object: T) {
    if let Ok(mut lent) = held.try_borrow_mut() {
        *lent = Box::new(object);
    }
}

pub struct AcordMoved;

fn acord_obj_cloned<T: std::any::Any + Clone>(a: &Abi) -> T {
    acord_obj_ref::<T>(&acord_obj_lent(&acord_obj_held(a))).clone()
}

#[no_mangle]
pub extern "C" fn acord__obj_typename(h: u64, out: *mut Abi) {
    let (ptr, len) = OBJECTS.with(|t| {
        t.borrow()
            .get(h as usize)
            .and_then(|o| o.as_ref())
            .map(|(_, ty, _, _)| (ty.as_ptr(), ty.len()))
            .unwrap_or((std::ptr::null(), 0))
    });
    unsafe {
        std::ptr::write(out, Abi { tag: 3, num: f64::NAN, ptr, len, handle: 0 });
    }
}

#[no_mangle]
pub extern "C" fn acord__obj_debug(h: u64, out: *mut Abi) {
    let shown = OBJECTS.with(|t| {
        let t = t.borrow();
        let (held, _, shower, _) = t.get(h as usize).and_then(|o| o.as_ref())?;
        let shower = (*shower)?;
        let lent = held.try_borrow().ok()?;
        Some(shower(&**lent))
    });
    let (ptr, len) = match shown {
        Some(text) => STRBUF.with(|b| {
            let mut b = b.borrow_mut();
            b.push(text);
            let held = b.last().expect("the text was just pushed");
            (held.as_ptr(), held.len())
        }),
        None => (std::ptr::null(), 0),
    };
    unsafe {
        std::ptr::write(out, Abi { tag: 3, num: f64::NAN, ptr, len, handle: 0 });
    }
}

#[no_mangle]
pub extern "C" fn acord__obj_field(h: u64, ptr: *const u8, len: usize, out: *mut Abi) {
    let name = std::str::from_utf8(unsafe { std::slice::from_raw_parts(ptr, len) }).unwrap_or("");
    let found = OBJECTS.with(|t| {
        let (held, _, _, fields) = t.borrow().get(h as usize).and_then(|o| o.clone())?;
        let fields = fields?;
        let lent = held.try_borrow().ok()?;
        fields(&**lent, name)
    });
    unsafe {
        std::ptr::write(out, found.unwrap_or_else(Abi::void));
    }
}

pub struct Wrap<T>(pub T);

pub trait ViaScalar {
    fn to_abi(&self) -> Abi;
}
impl<T: IntoAbi + Clone> ViaScalar for Wrap<T> {
    #[inline]
    fn to_abi(&self) -> Abi { self.0.clone().into_abi() }
}

pub trait ViaHandle {
    fn to_abi(&self) -> Abi;
}
impl<T: std::any::Any + Clone> ViaHandle for &Wrap<T> {
    #[inline]
    fn to_abi(&self) -> Abi {
        Abi::handle(acord_obj_store(Box::new(self.0.clone()), std::any::type_name::<T>()))
    }
}

pub trait AbiTag {
    const TAG: u16;
}
impl AbiTag for f64 { const TAG: u16 = 1; }
impl AbiTag for f32 { const TAG: u16 = 1; }
impl AbiTag for bool { const TAG: u16 = 2; }
impl AbiTag for () { const TAG: u16 = 6; }
impl AbiTag for String { const TAG: u16 = 3; }
impl AbiTag for str { const TAG: u16 = 3; }
impl<T: AbiTag + ?Sized> AbiTag for &T { const TAG: u16 = T::TAG | 0x8000; }
impl<T: AbiTag> AbiTag for Vec<T> { const TAG: u16 = 7 | ((T::TAG & 0xff) << 8); }
impl<T: AbiTag> AbiTag for [T] { const TAG: u16 = 7 | ((T::TAG & 0xff) << 8); }
impl<T: AbiTag, const N: usize> AbiTag for [T; N] { const TAG: u16 = 7 | ((T::TAG & 0xff) << 8) | 0x2000; }
impl<T: AbiTag> AbiTag for Option<T> { const TAG: u16 = 7 | ((T::TAG & 0xff) << 8); }
impl<T: AbiTag, E> AbiTag for Result<T, E> { const TAG: u16 = T::TAG | 0x4000; }
macro_rules! acord_int_tag {
    ($($t:ty),*) => { $( impl AbiTag for $t { const TAG: u16 = 1; } )* };
}
acord_int_tag!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);

pub struct Probe<T: ?Sized>(pub std::marker::PhantomData<T>);
pub trait ProbeScalar {
    fn tag(&self) -> u16;
}
impl<T: AbiTag + ?Sized> ProbeScalar for Probe<T> {
    #[inline]
    fn tag(&self) -> u16 { T::TAG }
}
pub trait ProbeHandle {
    fn tag(&self) -> u16;
}
impl<T: ?Sized> ProbeHandle for &Probe<T> {
    #[inline]
    fn tag(&self) -> u16 { 4 }
}

pub fn acord_nil<T>() -> T { unreachable!() }
pub fn acord_probe_of<T>(_: impl FnOnce() -> T) -> Probe<T> { Probe(std::marker::PhantomData) }

pub fn acord_arg_probe<A, R>(_: impl FnOnce(A) -> R) -> Probe<A> { Probe(std::marker::PhantomData) }

pub fn acord_nil_like<T>(_made_by: impl FnOnce() -> T) -> T { unreachable!() }

pub fn acord_ok_nil_like<T, E>(_made_by: impl FnOnce() -> Result<T, E>) -> T { unreachable!() }
"#;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ArgKind {
    Scalar,
    Handle,
    HandleRef,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Member {
    #[default]
    Path,
    Method,
    Field,
}

pub const TAG_REF: u16 = 0x8000;
pub const TAG_FALLIBLE: u16 = 0x4000;
pub const TAG_SEQ: u16 = 7;
pub const TAG_ERR: u16 = 8;
pub const TAG_FIXED: u16 = 0x2000;
pub const TAG_OBJECT: u16 = 4;

pub fn tag_base(tag: u16) -> u16 { tag & 0xff }
pub fn tag_elem(tag: u16) -> u16 { (tag >> 8) & 0x1f }
pub fn tag_is_ref(tag: u16) -> bool { tag & TAG_REF != 0 }

pub fn staging_type(tag: u16) -> Option<String> {
    match tag_base(tag) {
        1 => Some("f64".to_string()),
        2 => Some("bool".to_string()),
        3 => Some("String".to_string()),
        TAG_SEQ if tag & TAG_FIXED != 0 => staging_type(tag_elem(tag)).map(|e| format!("[{e}; _]")),
        TAG_SEQ => staging_type(tag_elem(tag)).map(|e| format!("Vec<{e}>")),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub struct CrateCall {
    pub mangled: String,
    pub rust_path: String,
    pub arity: usize,
    pub arg_kinds: Vec<ArgKind>,
    pub arg_tags: Vec<u16>,
    pub ret_tag: u16,
    pub member: Member,
    pub fallible: bool,
    pub receiver: Option<Receiver>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Receiver {
    pub made_by: String,
    pub fallible: bool,
}

const RESULT_TYPE_PREFIX: &str = "core::result::Result<";

pub fn is_result_type(type_name: &str) -> bool {
    type_name.starts_with(RESULT_TYPE_PREFIX)
}

pub fn held_type_name(type_name: &str) -> &str {
    let Some(inside) = type_name.strip_prefix(RESULT_TYPE_PREFIX) else { return type_name };
    let mut depth = 0usize;
    for (at, c) in inside.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => return &inside[..at],
            _ => {}
        }
    }
    type_name
}

pub fn flat_arity(c: &CrateCall) -> Option<usize> {
    if c.member != Member::Path || c.ret_tag != 1 {
        return None;
    }
    if c.arg_tags.len() != c.arity {
        return None;
    }
    c.arg_tags.iter().all(|&t| t == 1).then_some(c.arity)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FlatPart {
    Number,
    Text,
    Numbers,
    Object,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FlatSignature {
    pub params: Vec<FlatPart>,
    pub ret: FlatPart,
}

pub fn flat_part(tag: u16) -> Option<FlatPart> {
    match (tag_base(tag), tag_elem(tag)) {
        (1 | 2, _) => Some(FlatPart::Number),
        (3, _) => Some(FlatPart::Text),
        (4, _) => Some(FlatPart::Object),
        (TAG_SEQ, 1) => Some(FlatPart::Numbers),
        _ => None,
    }
}

pub fn flat_signature(c: &CrateCall) -> Option<FlatSignature> {
    if c.member != Member::Path || c.arg_tags.len() != c.arity {
        return None;
    }
    let params = c.arg_tags.iter().map(|&t| flat_part(t)).collect::<Option<Vec<_>>>()?;
    Some(FlatSignature { params, ret: flat_part(c.ret_tag)? })
}

pub fn classify_arg_kinds(calls: &mut [CrateCall], lib: &dyn super::foreign::Symbols) {
    for c in calls.iter_mut() {
        if let Some(k) = lib.address(&format!("{}__kind", c.mangled)) {
            let k = unsafe { std::mem::transmute::<*const u8, unsafe extern "C" fn() -> u16>(k) };
            c.ret_tag = unsafe { k() };
        }
        if c.arity == 0 {
            continue;
        }
        let Some(f) = lib.address(&format!("{}__argtags", c.mangled)) else {
            continue;
        };
        let f = unsafe { std::mem::transmute::<*const u8, unsafe extern "C" fn(*mut u16)>(f) };
        let mut tags = vec![0u16; c.arity];
        unsafe { f(tags.as_mut_ptr()) };
        c.arg_kinds = tags
            .iter()
            .map(|&t| match (tag_base(t), tag_is_ref(t)) {
                (4, true) => ArgKind::HandleRef,
                (4, false) => ArgKind::Handle,
                _ => ArgKind::Scalar,
            })
            .collect();
        c.arg_tags = tags;
    }
}

pub fn classify_arg_kinds_from_path(path: &std::path::Path, calls: &mut [CrateCall]) {
    if let Ok(lib) = unsafe { libloading::Library::new(path) } {
        classify_arg_kinds(calls, &lib);
    }
}

pub fn mangle(segments_after_crate: &[String]) -> String {
    mangle_with(segments_after_crate, &[])
}

pub fn mangle_with(segments_after_crate: &[String], type_args: &[String]) -> String {
    let mut s = String::from("acord");
    for seg in segments_after_crate {
        s.push_str("__");
        s.push_str(&seg.replace('-', "_"));
    }
    for ty in type_args {
        s.push_str("__T_");
        s.extend(ty.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }));
    }
    s
}

pub fn in_shim(type_args: &[String]) -> Vec<String> {
    type_args.iter().map(|ty| ty.replace("crate::", "")).collect()
}

fn rust_path_with(segments_after_crate: &[String], type_args: &[String]) -> String {
    let base = segments_after_crate
        .iter()
        .map(|s| s.replace('-', "_"))
        .collect::<Vec<_>>()
        .join("::");
    if type_args.is_empty() {
        return base;
    }
    format!("{base}::<{}>", type_args.join(", "))
}

pub fn crate_aliases(stmts: &[Stmt]) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    for s in stmts {
        if let Stmt::Use(segs, false, alias) = s
            && segs.first().map(|s| s.as_str()) == Some("crate") && segs.len() >= 2
        {
            let bound = alias.clone().unwrap_or_else(|| segs[segs.len() - 1].clone());
            out.insert(bound, segs.clone());
        }
    }
    out
}

pub fn resolve_crate_aliases(stmts: &mut [Stmt]) {
    let aliases = crate_aliases(stmts);
    if aliases.is_empty() {
        return;
    }
    for s in stmts.iter_mut() {
        rewrite_stmt(s, &aliases);
    }
}

type Aliases = HashMap<String, Vec<String>>;

fn expand_head(segments: &[String], aliases: &Aliases) -> Option<Vec<String>> {
    let head = segments.first()?;
    if head == "crate" {
        return None;
    }
    let alias = aliases.get(head)?;
    let mut out = alias.clone();
    out.extend_from_slice(&segments[1..]);
    Some(out)
}

fn rewrite_stmt(s: &mut Stmt, aliases: &Aliases) {
    match s {
        Stmt::Let(_, _, e)
        | Stmt::Const(_, _, e)
        | Stmt::Assign(_, e)
        | Stmt::Return(e)
        | Stmt::ExprStmt(e)
        | Stmt::CellAssign { value: e, .. } => rewrite_expr(e, aliases),
        Stmt::PathAssign(t, e) => {
            rewrite_expr(t, aliases);
            rewrite_expr(e, aliases);
        }
        Stmt::While(c, b) => {
            rewrite_expr(c, aliases);
            b.iter_mut().for_each(|s| rewrite_stmt(s, aliases));
        }
        Stmt::IfElse(c, t, e) => {
            rewrite_expr(c, aliases);
            t.iter_mut().for_each(|s| rewrite_stmt(s, aliases));
            if let Some(e) = e {
                e.iter_mut().for_each(|s| rewrite_stmt(s, aliases));
            }
        }
        Stmt::ForLoop(_, it, b) => {
            rewrite_expr(it, aliases);
            b.iter_mut().for_each(|s| rewrite_stmt(s, aliases));
        }
        Stmt::FnDef { body, .. } => body.iter_mut().for_each(|s| rewrite_stmt(s, aliases)),
        Stmt::ImplBlock { methods, .. } => {
            methods.iter_mut().for_each(|s| rewrite_stmt(s, aliases))
        }
        Stmt::Use(..)
        | Stmt::Enable(..)
        | Stmt::SolveDef { .. }
        | Stmt::TraitDef { .. }
        | Stmt::StructDef { .. }
        | Stmt::EnumDef { .. } => {}
    }
}

fn rewrite_expr(e: &mut Expr, aliases: &Aliases) {
    match e {
        Expr::Lambda(def) => {
            std::rc::Rc::make_mut(def)
                .body
                .iter_mut()
                .for_each(|s| rewrite_stmt(s, aliases));
        }
        Expr::If(c, then_body, else_body) => {
            rewrite_expr(c, aliases);
            then_body.iter_mut().chain(else_body.iter_mut()).for_each(|s| rewrite_stmt(s, aliases));
        }
        Expr::StaticCall(base, member, args) => {
            args.iter_mut().for_each(|a| rewrite_expr(a, aliases));
            if let Some(segments) = expand_head(&[base.clone(), member.clone()], aliases) {
                *e = Expr::Path { segments, type_args: Vec::new(), args: Some(std::mem::take(args)) };
            }
        }
        Expr::Call(name, args) => {
            args.iter_mut().for_each(|a| rewrite_expr(a, aliases));
            if let Some(segments) = expand_head(std::slice::from_ref(name), aliases) {
                *e = Expr::Path { segments, type_args: Vec::new(), args: Some(std::mem::take(args)) };
            }
        }
        Expr::Path { segments, args, .. } => {
            if let Some(a) = args {
                a.iter_mut().for_each(|x| rewrite_expr(x, aliases));
            }
            if args.is_some() && let Some(expanded) = expand_head(segments, aliases) {
                *segments = expanded;
            }
        }
        Expr::MethodCall(recv, _, args) => {
            rewrite_expr(recv, aliases);
            args.iter_mut().for_each(|a| rewrite_expr(a, aliases));
        }
        Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
            rewrite_expr(a, aliases);
            rewrite_expr(b, aliases);
        }
        Expr::UnaryOp(_, a) | Expr::IsCheck(a, _) | Expr::Field(a, _) => rewrite_expr(a, aliases),
        Expr::Array(xs) => xs.iter_mut().for_each(|x| rewrite_expr(x, aliases)),
        Expr::Struct(fs) => fs.iter_mut().for_each(|(_, v)| rewrite_expr(v, aliases)),
        Expr::Num(_)
        | Expr::BigInt(_)
        | Expr::Rational(_)
        | Expr::Spice(_, _)
        | Expr::Str(_)
        | Expr::Bool(_)
        | Expr::Ident(_)
        | Expr::Qualified(_, _)
        | Expr::CellRef { .. }
        | Expr::SolveMacro { .. } => {}
    }
}

pub fn collect_crate_calls(stmts: &[Stmt]) -> Vec<CrateCall> {
    let mut out: Vec<CrateCall> = Vec::new();
    for s in stmts {
        s.visit_exprs(&mut |e| out.extend(crate_call(e)));
    }
    out.sort_by(|a, b| a.mangled.cmp(&b.mangled));
    out.dedup_by(|a, b| a.mangled == b.mangled);
    out
}

pub fn method_symbol(type_name: &str, member: &str) -> String {
    format!("{}__{member}", mangle_type_name(type_name))
}

pub fn mangle_type_name(type_name: &str) -> String {
    let mut s = String::from("acord");
    for seg in type_name.split("::") {
        s.push_str("__");
        s.extend(seg.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }));
    }
    s
}

pub fn collect_method_wrappers(
    stmts: &[Stmt],
    rettypes: &HashMap<String, String>,
) -> Vec<CrateCall> {
    let mut ctx = MethodCollect { vars: HashMap::new(), rettypes, out: Vec::new(), seen: HashSet::new() };
    ctx.walk_stmts(stmts);
    ctx.out
}

#[derive(Clone)]
struct Foreign {
    ty_segs: Vec<String>,
    type_name: String,
    receiver: Receiver,
}

struct MethodCollect<'a> {
    vars: HashMap<String, Foreign>,
    rettypes: &'a HashMap<String, String>,
    out: Vec<CrateCall>,
    seen: HashSet<String>,
}

impl MethodCollect<'_> {
    fn foreign_type(&self, e: &Expr) -> Option<Foreign> {
        match e {
            Expr::Ident(v) => self.vars.get(v).cloned(),
            Expr::Path { segments, type_args, args: Some(args) }
                if segments.first().map(|s| s.as_str()) == Some("crate") && segments.len() >= 3 =>
            {
                let rest = &segments[1..];
                let type_args = in_shim(type_args);
                let type_name = self.rettypes.get(&mangle_with(rest, &type_args))?.clone();
                let placeholders = vec!["acord_nil()"; args.len()].join(", ");
                let receiver = Receiver {
                    made_by: format!("{}({placeholders})", rust_path_with(rest, &type_args)),
                    fallible: is_result_type(&type_name),
                };
                Some(Foreign { ty_segs: rest[..rest.len() - 1].to_vec(), type_name, receiver })
            }
            _ => None,
        }
    }

    fn emit(&mut self, on: Foreign, member: &str, nargs: usize, kind: Member) {
        let Foreign { ty_segs, type_name, receiver } = on;
        let mangled = method_symbol(held_type_name(&type_name), member);
        if !self.seen.insert(mangled.clone()) {
            return;
        }
        let mut arg_kinds = vec![ArgKind::HandleRef];
        arg_kinds.extend(std::iter::repeat_n(ArgKind::Scalar, nargs));
        self.out.push(CrateCall {
            mangled,
            rust_path: format!("{}::{}", ty_segs.join("::"), member),
            arity: 1 + nargs,
            arg_kinds,
            arg_tags: vec![0; 1 + nargs],
            ret_tag: 0,
            member: kind,
            fallible: false,
            receiver: Some(receiver),
        });
    }

    fn walk_stmts(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            match s {
                Stmt::Let(name, None, e) | Stmt::Const(name, None, e) => {
                    self.walk_expr(e);
                    if let Some(ty) = self.foreign_type(e) {
                        self.vars.insert(name.clone(), ty);
                    }
                }
                Stmt::Let(_, _, e) | Stmt::Const(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => {
                    self.walk_expr(e)
                }
                Stmt::While(c, b) => {
                    self.walk_expr(c);
                    self.walk_stmts(b);
                }
                Stmt::IfElse(c, t, e) => {
                    self.walk_expr(c);
                    self.walk_stmts(t);
                    if let Some(e) = e {
                        self.walk_stmts(e);
                    }
                }
                Stmt::ForLoop(_, it, b) => {
                    self.walk_expr(it);
                    self.walk_stmts(b);
                }
                Stmt::FnDef { body, .. } => self.walk_stmts(body),
                _ => {}
            }
        }
    }

    fn walk_expr(&mut self, e: &Expr) {
        match e {
            Expr::MethodCall(recv, method, args) => {
                self.walk_expr(recv);
                for a in args {
                    self.walk_expr(a);
                }
                if let Some(on) = self.foreign_type(recv) {
                    self.emit(on, method, args.len(), Member::Method);
                }
            }
            Expr::Field(recv, field) => {
                self.walk_expr(recv);
                if let Some(on) = self.foreign_type(recv) {
                    self.emit(on, field, 0, Member::Field);
                }
            }
            Expr::Path { args: Some(args), .. } => args.iter().for_each(|a| self.walk_expr(a)),
            Expr::Call(_, args) => args.iter().for_each(|a| self.walk_expr(a)),
            Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
                self.walk_expr(a);
                self.walk_expr(b);
            }
            Expr::UnaryOp(_, a) | Expr::IsCheck(a, _) => self.walk_expr(a),
            Expr::Array(xs) => xs.iter().for_each(|x| self.walk_expr(x)),
            Expr::Struct(fs) => fs.iter().for_each(|(_, v)| self.walk_expr(v)),
            _ => {}
        }
    }
}

pub fn crate_deps(stmts: &[Stmt]) -> Vec<String> {
    let mut out = Vec::new();
    for s in stmts {
        if let Stmt::Use(segs, _, _) = s
            && segs.first().map(|s| s.as_str()) == Some("crate") && segs.len() >= 2
            && !out.contains(&segs[1])
        {
            out.push(segs[1].clone());
        }
    }
    out
}

pub fn wrapper_names(calls: &[CrateCall]) -> std::sync::Arc<[String]> {
    calls.iter().map(|call| call.mangled.clone()).collect()
}

fn prelude() -> String {
    format!(
        "{ABI_PRELUDE}\nconst _: () = {{\n    use std::mem::{{offset_of, size_of}};\n    assert!(size_of::<Abi>() == {ABI_SIZE});\n    assert!(offset_of!(Abi, tag) == {ABI_OFF_TAG});\n    assert!(offset_of!(Abi, num) == {ABI_OFF_NUM});\n    assert!(offset_of!(Abi, ptr) == {ABI_OFF_PTR});\n    assert!(offset_of!(Abi, len) == {ABI_OFF_LEN});\n    assert!(offset_of!(Abi, handle) == {ABI_OFF_HANDLE});\n}};\n"
    )
}

pub fn emit_shim(calls: &[CrateCall]) -> String {
    let mut out = prelude();
    out.push('\n');
    for c in calls {
        out.push_str(&emit_wrapper(c));
        out.push('\n');
    }
    out
}

pub fn emit_probe_shim(calls: &[CrateCall]) -> String {
    let mut out = prelude();
    out.push('\n');
    for c in calls {
        out.push_str(&emit_kind_probe(c));
        out.push('\n');
        out.push_str(&emit_argtags_probe(c));
        out.push('\n');
        out.push_str(&emit_rettypename_probe(c));
        out.push('\n');
    }
    out
}

fn probe_call(c: &CrateCall, focus: Option<usize>) -> String {
    let arg = |i: usize| -> String {
        match focus {
            Some(f) if f == i => "__a".to_string(),
            _ => "acord_nil()".to_string(),
        }
    };
    let member = member_name(&c.rust_path);
    match (&c.receiver, c.member) {
        (Some(receiver), Member::Field) => format!("{}.{member}", placeholder(receiver)),
        (Some(receiver), _) => {
            let args: Vec<String> = (1..c.arity).map(arg).collect();
            format!("{}.{member}({})", placeholder(receiver), args.join(", "))
        }
        (None, Member::Field) => format!("acord_nil::<{ty}>().{member}", ty = recv_type(&c.rust_path)),
        (None, _) => {
            let args: Vec<String> = (0..c.arity).map(arg).collect();
            format!("{}({})", c.rust_path, args.join(", "))
        }
    }
}

fn placeholder(receiver: &Receiver) -> String {
    match receiver.fallible {
        true => format!("acord_ok_nil_like(|| {})", receiver.made_by),
        false => format!("acord_nil_like(|| {})", receiver.made_by),
    }
}

fn emit_rettypename_probe(c: &CrateCall) -> String {
    format!(
        "#[no_mangle]\npub extern \"C\" fn {mangled}__rettypename(out: *mut Abi) {{\n    fn name_of<T>(_: impl FnOnce() -> T) -> &'static str {{ std::any::type_name::<T>() }}\n    let ty = name_of(|| {call});\n    unsafe {{ std::ptr::write(out, Abi {{ tag: 3, num: f64::NAN, ptr: ty.as_ptr(), len: ty.len(), handle: 0 }}); }}\n}}\n",
        mangled = c.mangled,
        call = probe_call(c, None),
    )
}

pub fn query_rettypenames(calls: &[CrateCall], lib: &dyn super::foreign::Symbols) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for c in calls {
        if let Some(f) = lib.address(&format!("{}__rettypename", c.mangled)) {
            let f = unsafe { std::mem::transmute::<*const u8, unsafe extern "C" fn(*mut ForeignAbi)>(f) };
            let mut a = ForeignAbi::empty();
            unsafe { f(&mut a) };
            if !a.ptr.is_null() && a.len > 0 {
                let bytes = unsafe { std::slice::from_raw_parts(a.ptr, a.len) };
                out.insert(c.mangled.clone(), String::from_utf8_lossy(bytes).into_owned());
            }
        }
    }
    out
}

pub fn query_rettypenames_from_path(path: &std::path::Path, calls: &[CrateCall]) -> HashMap<String, String> {
    match unsafe { libloading::Library::new(path) } {
        Ok(lib) => query_rettypenames(calls, &lib),
        Err(_) => HashMap::new(),
    }
}

fn emit_kind_probe(c: &CrateCall) -> String {
    format!(
        "#[no_mangle]\npub extern \"C\" fn {mangled}__kind() -> u16 {{\n    (&acord_probe_of(|| {call})).tag()\n}}\n",
        mangled = c.mangled,
        call = probe_call(c, None),
    )
}

fn emit_argtags_probe(c: &CrateCall) -> String {
    if c.arity == 0 {
        return format!(
            "#[no_mangle]\npub extern \"C\" fn {}__argtags(_out: *mut u16) {{}}\n",
            c.mangled
        );
    }
    if c.member == Member::Field {
        return format!(
            "#[no_mangle]\npub extern \"C\" fn {mangled}__argtags(out: *mut u16) {{\n    unsafe {{ *out = {tag}; }}\n}}\n",
            mangled = c.mangled,
            tag = 4 | TAG_REF,
        );
    }
    let mut body = String::new();
    let first = match c.receiver {
        Some(_) => {
            body.push_str(&format!("    unsafe {{ *out = {}; }}\n", 4 | TAG_REF));
            1
        }
        None => 0,
    };
    for i in first..c.arity {
        body.push_str(&format!(
            "    unsafe {{ *out.add({i}) = (&acord_arg_probe(|__a| {call})).tag(); }}\n",
            i = i,
            call = probe_call(c, Some(i)),
        ));
    }
    format!(
        "#[no_mangle]\npub extern \"C\" fn {mangled}__argtags(out: *mut u16) {{\n{body}}}\n",
        mangled = c.mangled,
        body = body,
    )
}

fn emit_wrapper(c: &CrateCall) -> String {
    let has_ref = c.arg_kinds.iter().any(|k| matches!(k, ArgKind::HandleRef));
    let inner = if has_ref { emit_wrapper_byref(c) } else { emit_wrapper_flat(c) };
    let wrapper = format!(
        "#[no_mangle]\npub extern \"C\" fn {mangled}(out: *mut Abi, args: *const Abi, n: usize) {{\n    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {{\n{inner}    }}))\n    .unwrap_or_else(|p| acord_err_abi(acord_panic_text(p)));\n    unsafe {{ std::ptr::write(out, r); }}\n}}\n",
        mangled = c.mangled,
        inner = inner,
    );
    let wrapper = match flat_arity(c) {
        Some(n) => format!("{wrapper}\n{}", emit_wrapper_flat_abi(c, n)),
        None => wrapper,
    };
    match c.member {
        Member::Path => format!("{wrapper}\n{}", emit_kind_probe(c)),
        _ => wrapper,
    }
}

fn emit_wrapper_flat_abi(c: &CrateCall, arity: usize) -> String {
    let mut params: Vec<String> = (0..arity).map(|i| format!("a{i}: f64")).collect();
    params.push("err: *mut Abi".to_string());
    let args: Vec<String> =
        (0..arity).map(|i| format!("FromAbi::from_abi(&Abi::num(a{i}))")).collect();
    format!(
        "#[no_mangle]\npub extern \"C\" fn {mangled}__flat({params}) -> f64 {{\n    let a = std::panic::catch_unwind(|| IntoAbi::into_abi({path}({args})))\n        .unwrap_or_else(|p| acord_err_abi(acord_panic_text(p)));\n    acord_flat_number(a, err)\n}}\n",
        mangled = c.mangled,
        params = params.join(", "),
        path = c.rust_path,
        args = args.join(", "),
    )
}

fn arg_tag(c: &CrateCall, i: usize) -> u16 {
    c.arg_tags.get(i).copied().unwrap_or(0)
}

fn emit_stage_bindings(c: &CrateCall, skip_receiver: bool) -> (String, Vec<String>) {
    let mut pre = String::new();
    let mut passed = Vec::new();
    for (i, k) in c.arg_kinds.iter().enumerate() {
        let tag = arg_tag(c, i);
        match k {
            ArgKind::Scalar => match staging_type(tag) {
                Some(ty) => {
                    pre.push_str(&format!(
                        "        let __a{i}: {ty} = FromAbi::from_abi(&s[{i}]);\n"
                    ));
                    passed.push(if tag_is_ref(tag) {
                        format!("&__a{i}")
                    } else {
                        format!("__a{i}")
                    });
                }
                None => passed.push(format!("FromAbi::from_abi(&s[{i}])")),
            },
            ArgKind::Handle => {
                pre.push_str(&format!("        let __a{i} = acord_obj_cloned(&s[{i}]);\n"));
                passed.push(format!("__a{i}"));
            }
            ArgKind::HandleRef => {
                pre.push_str(&format!("        let __h{i} = acord_obj_held(&s[{i}]);\n        let __g{i} = acord_obj_lent(&__h{i});\n"));
                passed.push(match skip_receiver && i == 0 {
                    true => String::new(),
                    false => format!("acord_obj_ref(&__g{i})"),
                });
            }
        }
    }
    (pre, passed)
}

fn emit_wrapper_flat(c: &CrateCall) -> String {
    let (pre, passed) = emit_stage_bindings(c, false);
    let bind = if c.arity > 0 {
        "        let s = unsafe { std::slice::from_raw_parts(args, n) };\n".to_string()
    } else {
        "        let _ = (args, n);\n".to_string()
    };
    let call = format!("{path}({args})", path = c.rust_path, args = passed.join(", "));
    format!("{bind}{pre}        {}\n", returned(&call, c.fallible))
}

fn recv_type(rust_path: &str) -> &str {
    rust_path.rsplit_once("::").map(|(ty, _)| ty).unwrap_or(rust_path)
}

fn member_name(rust_path: &str) -> &str {
    rust_path.rsplit_once("::").map(|(_, m)| m).unwrap_or(rust_path)
}

fn emit_wrapper_byref(c: &CrateCall) -> String {
    let (staged, passed) = emit_stage_bindings(c, true);
    let pre =
        format!("        let s = unsafe {{ std::slice::from_raw_parts(args, n) }};\n{staged}");
    let call_args: Vec<String> = passed.into_iter().skip(1).collect();
    let recv = match &c.receiver {
        Some(Receiver { made_by, fallible: true }) => format!("acord_obj_ref_ok_like(&__g0, || {made_by}).clone()"),
        Some(Receiver { made_by, fallible: false }) => format!("acord_obj_ref_like(&__g0, || {made_by}).clone()"),
        None => format!("acord_obj_ref::<{ty}>(&__g0).clone()", ty = recv_type(&c.rust_path)),
    };
    let target = match c.member {
        Member::Field => format!("({recv}).{member}", member = member_name(&c.rust_path)),
        _ => format!(
            "({recv}).{member}({args})",
            member = member_name(&c.rust_path),
            args = call_args.join(", "),
        ),
    };
    format!("{pre}        {}\n", returned(&target, c.fallible))
}

fn returned(value: &str, fallible: bool) -> String {
    match fallible {
        true => format!("match {value} {{ Ok(v) => (&Wrap(v)).to_abi(), Err(e) => acord_err_abi(format!(\"{{:?}}\", e)) }}"),
        false => format!("(&Wrap({value})).to_abi()"),
    }
}

fn crate_call(e: &Expr) -> Option<CrateCall> {
    let Expr::Path { segments, type_args, args: Some(args) } = e else { return None };
    if segments.first().map(|s| s.as_str()) != Some("crate") || segments.len() < 2 {
        return None;
    }
    let rest = &segments[1..];
    let type_args = in_shim(type_args);
    Some(CrateCall {
        mangled: mangle_with(rest, &type_args),
        rust_path: rust_path_with(rest, &type_args),
        arity: args.len(),
        arg_kinds: vec![ArgKind::Scalar; args.len()],
        arg_tags: vec![0; args.len()],
        ret_tag: 0,
        member: Member::Path,
        fallible: false,
        receiver: None,
    })
}

pub fn shim_symbol_names(calls: &[CrateCall]) -> HashSet<String> {
    calls.iter().map(|c| c.mangled.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "compiles the shim prelude with rustc to prove scalar->tag1 / object->tag4 / kind-probe; run with --ignored"]
    fn prelude_autoref_dispatches_scalar_and_handle() {
        let harness = format!(
            "{ABI_PRELUDE}\n\n#[derive(Clone)]\nstruct Obj(u32);\nfn mk_f64() -> f64 {{ 3.5 }}\nfn mk_obj() -> Obj {{ Obj(7) }}\nfn probe_ty<O>(_: fn() -> O) -> Probe<O> {{ Probe(std::marker::PhantomData) }}\nfn main() {{\n    assert_eq!((&Wrap(mk_f64())).to_abi().tag, 1);\n    assert_eq!((&Wrap(mk_f64())).to_abi().num, 3.5);\n    let h = (&Wrap(mk_obj())).to_abi();\n    assert_eq!(h.tag, 4);\n    assert_eq!((&probe_ty(mk_f64)).tag(), 1);\n    assert_eq!((&probe_ty(mk_obj)).tag(), 4);\n    println!(\"SHIM_HANDLE_OK\");\n}}\n"
        );
        let dir = std::env::temp_dir().join(format!("acord-prelude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("h.rs");
        std::fs::write(&src, harness).unwrap();
        let bin = dir.join("h");
        let build = crate::crate_shim::shim_rustc()
            .args(["--edition", "2021", "-O"])
            .arg(&src)
            .arg("-o")
            .arg(&bin)
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(
            build.status.success(),
            "prelude failed to compile:\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = std::process::Command::new(&bin).output().unwrap();
        assert!(run.status.success(), "harness run failed");
        assert!(String::from_utf8_lossy(&run.stdout).contains("SHIM_HANDLE_OK"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn handle_arg_emits_a_cloned_object_not_from_abi() {
        let call = CrateCall {
            mangled: "acord__glam__Vec3__dot".into(),
            rust_path: "glam::Vec3::dot".into(),
            arity: 2,
            arg_kinds: vec![ArgKind::Handle, ArgKind::Handle],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let shim = emit_shim(std::slice::from_ref(&call));
        assert!(shim.contains("acord_obj_cloned(&s[0])"), "{shim}");
        assert!(shim.contains("acord_obj_cloned(&s[1])"), "{shim}");
        assert!(shim.contains("glam::Vec3::dot("), "{shim}");
        assert!(!shim.contains("FromAbi::from_abi"), "handle args must not read from_abi: {shim}");
    }

    #[test]
    fn scalar_args_still_emit_from_abi() {
        let call = CrateCall {
            mangled: "acord__libm__sin".into(),
            rust_path: "libm::sin".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::Scalar],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let shim = emit_shim(std::slice::from_ref(&call));
        assert!(shim.contains("FromAbi::from_abi(&s[0])"), "{shim}");
        assert!(!shim.contains("acord_obj_cloned(&s[") && !shim.contains("acord_obj_held(&s["), "scalar wrapper must not extract a handle: {shim}");
    }

    fn calls_of(src: &str) -> Vec<CrateCall> {
        let mut stmts = acord_core::interp::parse_program(src).unwrap();
        resolve_crate_aliases(&mut stmts);
        collect_crate_calls(&stmts)
    }

    #[test]
    fn a_used_type_name_collects_as_its_full_crate_path() {
        let calls = calls_of("use crate::glam::Vec3\nfn f(x) {\n    return Vec3::splat(x)\n}");
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].mangled, "acord__glam__Vec3__splat");
        assert_eq!(calls[0].rust_path, "glam::Vec3::splat");
    }

    #[test]
    fn a_used_crate_name_collects_a_path_rooted_at_it() {
        let calls = calls_of("use crate::glam\nfn f(x) {\n    return glam::Vec3::splat(x)\n}");
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].rust_path, "glam::Vec3::splat");
    }

    #[test]
    fn a_used_function_name_collects_as_a_bare_call() {
        let calls = calls_of("use crate::libm::expm1\nfn f(x) {\n    return expm1(x)\n}");
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].mangled, "acord__libm__expm1");
        assert_eq!(calls[0].rust_path, "libm::expm1");
        assert_eq!(calls[0].arity, 1);
    }

    #[test]
    fn the_full_path_still_collects_unchanged() {
        let calls = calls_of("use crate::glam\nfn f(x) {\n    return crate::glam::Vec3::splat(x)\n}");
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].rust_path, "glam::Vec3::splat");
    }

    #[test]
    fn an_unused_name_is_left_alone() {
        let calls = calls_of("fn f(x) {\n    return Vec3::splat(x)\n}");
        assert!(calls.is_empty(), "{calls:?}");
    }

    #[test]
    fn aliases_resolve_inside_nested_expressions_and_bodies() {
        let src = "use crate::glam::Vec3\nfn f(x) {\n    let a = [Vec3::splat(x)]\n    for i in 0..2 {\n        a = push(a, Vec3::splat(i))\n    }\n    return Vec3::dot(a[0], a[1])\n}";
        let calls = calls_of(src);
        let names: HashSet<&str> = calls.iter().map(|c| c.rust_path.as_str()).collect();
        assert!(names.contains("glam::Vec3::splat"), "{calls:?}");
        assert!(names.contains("glam::Vec3::dot"), "{calls:?}");
    }

    #[test]
    fn a_sugared_receiver_still_collects_its_method_wrapper() {
        let mut stmts = acord_core::interp::parse_program(
            "use crate::glam::Vec3\nfn f(x) {\n    let v = Vec3::splat(x)\n    return v.length()\n}",
        )
        .unwrap();
        resolve_crate_aliases(&mut stmts);
        let mut rettypes = HashMap::new();
        rettypes.insert("acord__glam__Vec3__splat".to_string(), "glam::Vec3".to_string());
        let wrappers = collect_method_wrappers(&stmts, &rettypes);
        assert_eq!(wrappers.len(), 1, "{wrappers:?}");
        assert_eq!(wrappers[0].mangled, "acord__glam__Vec3__length");
    }

    #[test]
    fn deps_come_from_the_use_line_whatever_its_depth() {
        let stmts = acord_core::interp::parse_program("use crate::glam::Vec3\nuse crate::libm").unwrap();
        assert_eq!(crate_deps(&stmts), vec!["glam".to_string(), "libm".to_string()]);
    }

    #[test]
    fn collects_method_wrappers_named_from_the_type_name() {
        let src = "use crate::glam\nfn f(x) {\n    let v = crate::glam::Vec3::splat(x)\n    return v.length()\n}";
        let stmts = acord_core::interp::parse_program(src).unwrap();
        let mut rettypes = HashMap::new();
        rettypes.insert("acord__glam__Vec3__splat".to_string(), "glam::Vec3".to_string());
        let wrappers = collect_method_wrappers(&stmts, &rettypes);
        assert_eq!(wrappers.len(), 1, "{wrappers:?}");
        let w = &wrappers[0];
        assert_eq!(w.mangled, "acord__glam__Vec3__length");
        assert_eq!(w.rust_path, "glam::Vec3::length");
        assert_eq!(w.arg_kinds, vec![ArgKind::HandleRef]);
    }

    #[test]
    fn collects_inline_receiver_method_and_field() {
        let src = "use crate::glam\nfn f(x) {\n    let a = crate::glam::Vec3::splat(x).length()\n    let p = crate::glam::Vec3::splat(x)\n    return p.x\n}";
        let stmts = acord_core::interp::parse_program(src).unwrap();
        let mut rettypes = HashMap::new();
        rettypes.insert("acord__glam__Vec3__splat".to_string(), "glam::Vec3".to_string());
        let wrappers = collect_method_wrappers(&stmts, &rettypes);
        let names: std::collections::HashSet<&str> = wrappers.iter().map(|w| w.mangled.as_str()).collect();
        assert!(names.contains("acord__glam__Vec3__length"), "{wrappers:?}");
        assert!(names.contains("acord__glam__Vec3__x"), "{wrappers:?}");
    }

    #[test]
    fn method_on_untracked_receiver_is_ignored() {
        let src = "fn f(x) {\n    return x.length()\n}";
        let stmts = acord_core::interp::parse_program(src).unwrap();
        let wrappers = collect_method_wrappers(&stmts, &HashMap::new());
        assert!(wrappers.is_empty(), "{wrappers:?}");
    }

    #[test]
    fn a_member_is_reached_through_the_receiver_so_rust_picks_self_or_ref_self() {
        let length = CrateCall {
            mangled: "acord__glam__Vec3__length".into(),
            rust_path: "glam::Vec3::length".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Method,
            fallible: false,
            receiver: None,
        };
        let shim = emit_shim(std::slice::from_ref(&length));
        assert!(shim.contains("acord_obj_ref::<glam::Vec3>(&__g0)"), "receiver needs an explicit type: {shim}");
        assert!(shim.contains(".clone()).length()"), "method must be called on the receiver: {shim}");
        assert!(
            !shim.contains("glam::Vec3::length("),
            "a path call cannot satisfy a by-value `self` receiver: {shim}"
        );
    }

    #[test]
    fn a_field_wrapper_reads_the_field_instead_of_calling_it() {
        let x = CrateCall {
            mangled: "acord__glam__Vec3__x".into(),
            rust_path: "glam::Vec3::x".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Field,
            fallible: false,
            receiver: None,
        };
        let shim = emit_shim(std::slice::from_ref(&x));
        assert!(shim.contains(".clone()).x)"), "a field is read, never called: {shim}");
        assert!(!shim.contains(".x()"), "a field must not be emitted as a call: {shim}");
    }

    #[test]
    #[ignore = "rustc-compiles a by-value `self` method and a public field and proves both cross; run with --ignored"]
    fn by_value_receiver_and_field_both_work_against_rustc() {
        let area = CrateCall {
            mangled: "acord__shimlib__Rect__area".into(),
            rust_path: "Rect::area".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Method,
            fallible: false,
            receiver: None,
        };
        let w = CrateCall {
            mangled: "acord__shimlib__Rect__w".into(),
            rust_path: "Rect::w".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Field,
            fallible: false,
            receiver: None,
        };
        let make = CrateCall {
            mangled: "acord__shimlib__Rect__new".into(),
            rust_path: "Rect::new".into(),
            arity: 2,
            arg_kinds: vec![ArgKind::Scalar, ArgKind::Scalar],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let calls = [make, area, w];
        let shim = emit_shim(&calls);
        let lib_src = format!(
            "{shim}\n#[derive(Clone, Copy)]\npub struct Rect {{ pub w: f64, pub h: f64 }}\nimpl Rect {{\n    pub fn new(w: f64, h: f64) -> Rect {{ Rect {{ w, h }} }}\n    pub fn area(self) -> f64 {{ self.w * self.h }}\n}}\n"
        );

        let dir = std::env::temp_dir().join(format!("acord-byvalue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("lib.rs");
        std::fs::write(&src, lib_src).unwrap();
        let out_lib = dir.join(if cfg!(target_os = "macos") {
            "libshimlib.dylib"
        } else if cfg!(target_os = "windows") {
            "shimlib.dll"
        } else {
            "libshimlib.so"
        });
        let build = crate::crate_shim::shim_rustc()
            .args(["--crate-name", "shimlib", "--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg(&src)
            .arg("-o")
            .arg(&out_lib)
            .env_remove("CARGO_TARGET_DIR")
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        assert!(build.status.success(), "shim build failed:\n{}", String::from_utf8_lossy(&build.stderr));

        let lib = std::sync::Arc::new(unsafe { libloading::Library::new(&out_lib) }.expect("load"));
        let mut i = acord_core::interp::Interpreter::new();
        crate::foreign::CrateLayer::new(lib.clone(), wrapper_names(&calls)).apply(&mut i).unwrap();
        i.exec("let r = crate::shimlib::Rect::new(3, 4)").unwrap();
        let a = i.eval("r.area()").unwrap();
        assert!(matches!(a, acord_core::interp::Value::Number(n) if (n - 12.0).abs() < 1e-9), "by-value method: {a:?}");
        let again = i.eval("r.area()").unwrap();
        assert!(matches!(again, acord_core::interp::Value::Number(n) if (n - 12.0).abs() < 1e-9), "receiver was consumed: {again:?}");
        let w = i.eval("r.w").unwrap();
        assert!(matches!(w, acord_core::interp::Value::Number(n) if (n - 3.0).abs() < 1e-9), "field read: {w:?}");

        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn byref_wrapper_reads_its_receiver_where_it_is_held() {
        let m = CrateCall {
            mangled: "acord__Mesh__measure".into(),
            rust_path: "Mesh::measure".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Method,
            fallible: false,
            receiver: None,
        };
        let shim = emit_shim(std::slice::from_ref(&m));
        assert!(shim.contains("let __h0 = acord_obj_held(&s[0]);"), "{shim}");
        assert!(shim.contains("acord_obj_ref::<Mesh>(&__g0)"), "{shim}");
        assert!(!shim.contains("acord_obj_cloned(&s[0])"), "a by-ref receiver must not be copied out whole: {shim}");
    }

    #[test]
    #[ignore = "rustc-compiles a by-ref (&self) wrapper and proves the object survives a second call; run with --ignored"]
    fn byref_wrapper_borrows_and_object_survives_repeat_calls() {
        let m = CrateCall {
            mangled: "acord__Mesh__measure".into(),
            rust_path: "Mesh::measure".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Method,
            fallible: false,
            receiver: None,
        };
        let shim = emit_shim(std::slice::from_ref(&m));
        let harness = format!(
            "{shim}\nstruct Mesh {{ n: u64 }}\nimpl Mesh {{ fn measure(&self) -> f64 {{ self.n as f64 * 2.0 }} }}\nfn main() {{\n    let h = acord_obj_store(Box::new(Mesh {{ n: 5 }}), \"Mesh\");\n    let a = [Abi {{ tag: 4, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: h }}];\n    let mut out = Abi::void();\n    acord__Mesh__measure(&mut out, a.as_ptr(), 1);\n    assert_eq!(out.num, 10.0, \"first call\");\n    let mut out2 = Abi::void();\n    acord__Mesh__measure(&mut out2, a.as_ptr(), 1);\n    assert_eq!(out2.num, 10.0, \"object was consumed by the first call\");\n    println!(\"BYREF_OK\");\n}}\n"
        );
        let dir = std::env::temp_dir().join(format!("acord-byref-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("h.rs");
        std::fs::write(&src, harness).unwrap();
        let bin = dir.join("h");
        let build = crate::crate_shim::shim_rustc()
            .args(["--edition", "2021", "-O"])
            .arg(&src)
            .arg("-o")
            .arg(&bin)
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(
            build.status.success(),
            "by-ref harness failed to compile:\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = std::process::Command::new(&bin).output().unwrap();
        assert!(run.status.success(), "harness run failed: {}", String::from_utf8_lossy(&run.stderr));
        assert!(String::from_utf8_lossy(&run.stdout).contains("BYREF_OK"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn probe_shim_has_kind_and_argtags_but_no_callable_wrapper() {
        let dot = CrateCall {
            mangled: "acord__glam__Vec3__dot".into(),
            rust_path: "glam::Vec3::dot".into(),
            arity: 2,
            arg_kinds: vec![ArgKind::Scalar, ArgKind::Scalar],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let probe = emit_probe_shim(std::slice::from_ref(&dot));
        assert!(probe.contains("acord__glam__Vec3__dot__kind"), "{probe}");
        assert!(probe.contains("acord__glam__Vec3__dot__argtags"), "{probe}");
        assert!(probe.contains("*out.add(0) = (&acord_arg_probe(|__a| glam::Vec3::dot(__a, acord_nil()))).tag()"), "{probe}");
        assert!(probe.contains("*out.add(1) = (&acord_arg_probe(|__a| glam::Vec3::dot(acord_nil(), __a))).tag()"), "{probe}");
        assert!(!probe.contains("(&Wrap("), "probe shim must emit no callable wrappers: {probe}");
    }

    #[test]
    fn mixed_scalar_and_handle_args_emit_the_right_token_each() {
        let call = CrateCall {
            mangled: "acord__sim__scale".into(),
            rust_path: "sim::scale".into(),
            arity: 2,
            arg_kinds: vec![ArgKind::Handle, ArgKind::Scalar],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let shim = emit_shim(std::slice::from_ref(&call));
        assert!(shim.contains("acord_obj_cloned(&s[0])"), "{shim}");
        assert!(shim.contains("FromAbi::from_abi(&s[1])"), "{shim}");
    }

    #[test]
    #[ignore = "co-compiles a shim against glam and passes stored foreign objects back in as by-value args; run with --ignored"]
    fn foreign_object_by_value_argument_extracts_and_calls() {
        #[repr(C)]
        struct Abi {
            tag: u8,
            num: f64,
            ptr: *const u8,
            len: usize,
            handle: u64,
        }
        impl Abi {
            fn empty() -> Abi {
                Abi { tag: 0, num: 0.0, ptr: std::ptr::null(), len: 0, handle: 0 }
            }
        }

        let splat = CrateCall {
            mangled: "acord__glam__Vec3__splat".into(),
            rust_path: "glam::Vec3::splat".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::Scalar],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let dot = CrateCall {
            mangled: "acord__glam__Vec3__dot".into(),
            rust_path: "glam::Vec3::dot".into(),
            arity: 2,
            arg_kinds: vec![ArgKind::Handle, ArgKind::Handle],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let shim_src = emit_shim(&[splat, dot]);
        assert!(shim_src.contains("acord_obj_cloned(&s[0])"), "{shim_src}");

        let dir = std::env::temp_dir().join(format!("acord-argextract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"shim\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\nglam = \"*\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("src").join("lib.rs"), &shim_src).unwrap();
        let build = crate::crate_shim::shim_cargo("cargo", &dir)
            .args(["build", "--quiet"])
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(build.status.success(), "shim build failed:\n{}", String::from_utf8_lossy(&build.stderr));
        let lib_path = std::fs::read_dir(dir.join("target").join("debug"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().and_then(|x| x.to_str()).map(|x| matches!(x, "dylib" | "so" | "dll")).unwrap_or(false))
            .expect("no dylib");

        let lib = unsafe { libloading::Library::new(&lib_path) }.expect("load");
        unsafe {
            let splat_fn: libloading::Symbol<extern "C" fn(*mut Abi, *const Abi, usize)> =
                lib.get(b"acord__glam__Vec3__splat").unwrap();
            let dot_fn: libloading::Symbol<extern "C" fn(*mut Abi, *const Abi, usize)> =
                lib.get(b"acord__glam__Vec3__dot").unwrap();

            let store = |x: f64| {
                let a = Abi { tag: 1, num: x, ptr: std::ptr::null(), len: 0, handle: 0 };
                let mut out = Abi::empty();
                splat_fn(&mut out, &a, 1);
                assert_eq!(out.tag, 4, "splat should return a handle");
                out.handle
            };
            let h0 = store(2.0);
            let h1 = store(2.0);

            let args = [
                Abi { tag: 4, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: h0 },
                Abi { tag: 4, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: h1 },
            ];
            let mut out = Abi::empty();
            dot_fn(&mut out, args.as_ptr(), 2);
            assert!((out.num - 12.0).abs() < 1e-4, "dot(splat(2), splat(2)) = {} (want 12)", out.num);
        }
        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod marshaling {
    use super::*;

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    fn staged(tag: u16) -> Option<String> {
        staging_type(tag)
    }

    mod staging_type {
        use super::{is, staged};

        #[test]
        fn a_scalar_tag_names_the_owned_type_a_parameter_is_decoded_into() {
            is(staged(1), Some("f64".to_string()), "tag 1")
                .expect("a numeric parameter stages into an f64 binding");

            is(staged(4), None, "tag 4")
                .expect("a handle has no owned staging type, so it takes the object path instead");
        }

        mod from_a_scalar_tag_names_the_owned_type_a_parameter_is_decoded_into {
            use super::super::{is, staged};
            use crate::crate_shim::{TAG_REF, TAG_SEQ};

            #[test]
            fn a_sequence_tag_names_a_vec_of_its_element_type() {
                is(staged(TAG_SEQ | (3 << 8)), Some("Vec<String>".to_string()), "seq of str")
                    .expect("the element tag in the high byte decides what the Vec holds");

                is(staged(TAG_SEQ), None, "seq with no element tag")
                    .expect("a sequence whose element is unnameable cannot be staged at all");
            }

            #[test]
            fn the_reference_bit_changes_how_a_value_is_passed_not_what_it_is() {
                is(staged(TAG_REF | 3), Some("String".to_string()), "&str parameter")
                    .expect("a &str parameter still stages into an owned String to borrow from");

                is(staged(TAG_REF | 4), None, "&Foreign parameter")
                    .expect("a borrowed foreign object has no owned staging type either");
            }

            #[test]
            fn nesting_composes_one_level_at_a_time() {
                is(
                    staged(TAG_SEQ | (1 << 8)),
                    Some("Vec<f64>".to_string()),
                    "seq of num",
                )
                .expect("a sequence of numbers stages into Vec<f64>");

                is(staged(TAG_SEQ | (TAG_SEQ << 8)), None, "seq of seq")
                    .expect("a sequence of sequences loses its inner element and cannot be staged");
            }
        }
    }

    mod emit_shim {
        use super::is;
        use crate::crate_shim::{emit_shim, ArgKind, CrateCall, Member};

        fn call_line(c: &CrateCall) -> String {
            emit_shim(std::slice::from_ref(c))
                .lines()
                .find(|l| l.contains("(&Wrap("))
                .unwrap_or_default()
                .trim()
                .to_string()
        }

        fn one_arg(tag: u16, kind: ArgKind) -> CrateCall {
            CrateCall {
                mangled: "acord__lib__f".into(),
                rust_path: "lib::f".into(),
                arity: 1,
                arg_kinds: vec![kind],
                arg_tags: vec![tag],
                ret_tag: 1,
                member: Member::Path,
                fallible: false,
                receiver: None,
            }
        }

        #[test]
        fn a_parameter_is_staged_into_a_typed_binding_before_the_call() {
            is(
                call_line(&one_arg(1, ArgKind::Scalar)),
                "(&Wrap(lib::f(__a0))).to_abi()".to_string(),
                "num parameter",
            )
            .expect("a staged parameter reaches the call by its binding name");

            is(
                call_line(&one_arg(4, ArgKind::Handle)),
                "(&Wrap(lib::f(__a0))).to_abi()".to_string(),
                "handle parameter",
            )
            .expect("a handle parameter also binds first, so the object table is read once");
        }

        mod from_a_parameter_is_staged_into_a_typed_binding_before_the_call {
            use super::super::is;
            use super::{call_line, one_arg};
            use crate::crate_shim::{emit_shim, ArgKind, TAG_REF, TAG_SEQ};

            #[test]
            fn a_reference_parameter_is_passed_as_a_borrow_of_its_binding() {
                is(
                    call_line(&one_arg(TAG_REF | 3, ArgKind::Scalar)),
                    "(&Wrap(lib::f(&__a0))).to_abi()".to_string(),
                    "&str parameter",
                )
                .expect("the reference bit makes the call borrow the staging binding");

                is(
                    call_line(&one_arg(3, ArgKind::Scalar)),
                    "(&Wrap(lib::f(__a0))).to_abi()".to_string(),
                    "String parameter",
                )
                .expect("without the bit the same tag moves the binding instead of borrowing it");
            }

            #[test]
            fn an_all_numeric_signature_also_gets_a_wrapper_with_no_abi_in_it() {
                let flat = emit_shim(std::slice::from_ref(&one_arg(1, ArgKind::Scalar)));
                is(
                    flat.contains("pub extern \"C\" fn acord__lib__f__flat(a0: f64, err: *mut Abi) -> f64"),
                    true,
                    "numeric signature",
                )
                .expect("a call that is numbers in and a number out is callable without the box");

                let boxed = emit_shim(std::slice::from_ref(&one_arg(TAG_SEQ | (1 << 8), ArgKind::Scalar)));
                is(boxed.contains("__flat"), false, "sequence signature")
                    .expect("a sequence parameter has no register form, so only the boxed wrapper exists");
            }

            #[test]
            fn a_fallible_return_never_takes_the_bare_wrapper() {
                use crate::crate_shim::{flat_arity, TAG_FALLIBLE};
                let infallible = one_arg(1, ArgKind::Scalar);
                is(flat_arity(&infallible), Some(1), "f64 return").expect("a plain number out qualifies");

                let mut fallible = one_arg(1, ArgKind::Scalar);
                fallible.ret_tag = 1 | TAG_FALLIBLE;
                is(flat_arity(&fallible), None, "Result<f64, E> return")
                    .expect("a bare f64 has nowhere to put an Err, so the boxed wrapper carries it");
            }

            #[test]
            fn the_binding_carries_the_rust_type_the_tag_names() {
                let shim = emit_shim(std::slice::from_ref(&one_arg(TAG_SEQ | (1 << 8), ArgKind::Scalar)));
                is(
                    shim.contains("let __a0: Vec<f64> = FromAbi::from_abi(&s[0]);"),
                    true,
                    "sequence binding",
                )
                .expect("a sequence parameter is annotated so rustc decodes the right element type");

                let handle = emit_shim(std::slice::from_ref(&one_arg(4, ArgKind::Handle)));
                is(handle.contains("let __a0: "), false, "handle binding")
                    .expect("a handle parameter carries no annotation, since only the crate knows its type");
            }
        }
    }
}

#[cfg(test)]
mod generic_items {
    use super::*;

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    const PROVIDER: &str = "\npub mod provider {\n    pub fn echo<T>(x: T) -> T { x }\n    pub fn first<T: Clone>(xs: Vec<T>) -> T { xs[0].clone() }\n}\n";

    fn build_cdylib(tag: &str, body: &str) -> Option<(std::path::PathBuf, libloading::Library)> {
        let dir = std::env::temp_dir().join(format!("acord-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).ok()?;
        let src = dir.join("lib.rs");
        std::fs::write(&src, body).ok()?;
        let out = dir.join(if cfg!(target_os = "macos") {
            format!("lib{tag}.dylib")
        } else if cfg!(target_os = "windows") {
            format!("{tag}.dll")
        } else {
            format!("lib{tag}.so")
        });
        let built = crate::crate_shim::shim_rustc()
            .args(["--crate-name", tag, "--crate-type", "cdylib", "--edition", "2021"])
            .arg(&src)
            .arg("-o")
            .arg(&out)
            .output()
            .ok()?;
        assert!(
            built.status.success(),
            "{tag} build failed:\n{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let lib = unsafe { libloading::Library::new(&out) }.expect("load");
        Some((dir, lib))
    }

    #[test]
    #[ignore = "compiles a generic provider with rustc; run with --ignored"]
    fn a_turbofish_instantiation_is_probed_and_called_as_its_own_symbol() {
        let src = "fn same(x) {\n    return crate::provider::echo::<f64>(x)\n}\nfn label(s) {\n    return crate::provider::echo::<String>(s)\n}\nfn head(xs) {\n    return crate::provider::first::<f64>(xs)\n}";
        let stmts = acord_core::interp::parse_program(src).expect("parse");
        let mut calls = collect_crate_calls(&stmts);
        is(calls.len(), 3, "collected calls")
            .expect("each distinct instantiation is collected as its own call");

        let mangled: Vec<String> = calls.iter().map(|c| c.mangled.clone()).collect();
        is(
            mangled,
            vec![
                "acord__provider__echo__T_String".to_string(),
                "acord__provider__echo__T_f64".to_string(),
                "acord__provider__first__T_f64".to_string(),
            ],
            "mangled symbols",
        )
        .expect("the type arguments are part of the symbol, so two instantiations cannot collide");

        let segs = vec!["provider".to_string(), "echo".to_string()];
        is(
            mangle_with(&segs, &["f64".to_string()]) == mangle_with(&segs, &["String".to_string()]),
            false,
            "distinct instantiations",
        )
        .expect("differing type arguments give differing symbols");

        is(
            mangle_with(&segs, &[]) == mangle_with(&segs, &[]),
            true,
            "dropped instantiations",
        )
        .expect("dropping the type arguments is exactly what would collapse them into one symbol");

        let probe = format!("{}{}", emit_probe_shim(&calls), PROVIDER);
        let Some((probe_dir, probe_lib)) = build_cdylib("gprobe", &probe) else {
            return;
        };

        let kinds: Vec<u16> = calls
            .iter()
            .map(|c| {
                let sym = format!("{}__kind", c.mangled);
                let f: libloading::Symbol<unsafe extern "C" fn() -> u16> =
                    unsafe { probe_lib.get(sym.as_bytes()) }.expect("kind symbol");
                unsafe { f() }
            })
            .collect();
        is(kinds, vec![3, 1, 1], "return tags")
            .expect("a generic item reports the return type of the instantiation, not of the definition");

        classify_arg_kinds(&mut calls, &probe_lib);
        is(
            calls.iter().map(|c| c.arg_tags.clone()).collect::<Vec<_>>(),
            vec![vec![3u16], vec![1u16], vec![TAG_SEQ | (1 << 8)]],
            "argument tags",
        )
        .expect("generic parameters are probed through the instantiation too");

        drop(probe_lib);
        std::fs::remove_dir_all(&probe_dir).ok();

        let real = format!("{}{}", emit_shim(&calls), PROVIDER);
        let Some((real_dir, real_lib)) = build_cdylib("greal", &real) else {
            return;
        };

        #[repr(C)]
        #[derive(Clone, Copy)]
        struct Cell {
            tag: u8,
            num: f64,
            ptr: *const u8,
            len: usize,
            handle: u64,
        }
        let cell = |tag: u8, num: f64| Cell { tag, num, ptr: std::ptr::null(), len: 0, handle: 0 };

        let echo: libloading::Symbol<unsafe extern "C" fn(*mut Cell, *const Cell, usize)> =
            unsafe { real_lib.get(b"acord__provider__echo__T_f64") }.expect("echo symbol");
        let mut out = cell(0, 0.0);
        let args = [cell(1, 7.5)];
        unsafe { echo(&mut out, args.as_ptr(), 1) };
        is((out.tag, out.num), (1u8, 7.5), "echo::<f64>(7.5)")
            .expect("a generic identity called through the shim returns its argument");

        let head: libloading::Symbol<unsafe extern "C" fn(*mut Cell, *const Cell, usize)> =
            unsafe { real_lib.get(b"acord__provider__first__T_f64") }.expect("first symbol");
        let items = [cell(1, 11.0), cell(1, 22.0)];
        let seq = Cell {
            tag: 7,
            num: f64::NAN,
            ptr: items.as_ptr() as *const u8,
            len: items.len(),
            handle: 0,
        };
        let mut out2 = cell(0, 0.0);
        let args2 = [seq];
        unsafe { head(&mut out2, args2.as_ptr(), 1) };
        is((out2.tag, out2.num), (1u8, 11.0), "first::<f64>([11, 22])")
            .expect("a generic over a sequence receives the flat form and reads its first element");

        let mut out_empty = cell(0, 0.0);
        let empty: [Cell; 0] = [];
        let seq_empty = Cell {
            tag: 7,
            num: f64::NAN,
            ptr: empty.as_ptr() as *const u8,
            len: 0,
            handle: 0,
        };
        let args_empty = [seq_empty];
        unsafe { head(&mut out_empty, args_empty.as_ptr(), 1) };
        is(out_empty.tag, 8u8, "first::<f64>([])")
            .expect("a panic inside the crate is caught by the wrapper and comes back as an error");

        let other = [cell(1, 33.0), cell(1, 22.0)];
        let seq_other = Cell {
            tag: 7,
            num: f64::NAN,
            ptr: other.as_ptr() as *const u8,
            len: other.len(),
            handle: 0,
        };
        let mut out3 = cell(0, 0.0);
        let args3 = [seq_other];
        unsafe { head(&mut out3, args3.as_ptr(), 1) };
        is((out3.tag, out3.num), (1u8, 33.0), "first::<f64>([33, 22])")
            .expect("the answer follows the sequence it was given, not the length or the tag alone");

        drop(real_lib);
        std::fs::remove_dir_all(&real_dir).ok();
    }
}
