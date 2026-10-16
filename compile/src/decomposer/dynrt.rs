use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use acord_core::interp::{
    assign_at, index_slot, iteration_items, make_complex, sorted_by_keys, value_is_kind, Expr, Frame, Interpreter, Op,
    Stmt, Value,
};

use super::callrt::{fail_with, CallState};
use super::strrt::RtSym;

pub const OPS: [Op; 17] = [
    Op::Add,
    Op::Sub,
    Op::Mul,
    Op::Div,
    Op::Mod,
    Op::Pow,
    Op::Eq,
    Op::Neq,
    Op::Lt,
    Op::Gt,
    Op::Lte,
    Op::Gte,
    Op::And,
    Op::Or,
    Op::Not,
    Op::Neg,
    Op::Strip,
];

pub const UNTYPED: i64 = 0;
pub const INHERITED: i64 = 1;

pub struct Declared(pub String);

pub fn op_code(op: Op) -> i64 {
    OPS.iter().position(|o| *o == op).expect("every operator has a code") as i64
}

#[cfg(test)]
thread_local! {
    static OUTSTANDING: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub fn outstanding() -> i64 {
    OUTSTANDING.with(|n| n.get())
}

pub fn boxed(v: Value) -> i64 {
    #[cfg(test)]
    OUTSTANDING.with(|n| n.set(n.get() + 1));
    Box::into_raw(Box::new(v)) as i64
}

pub fn unboxed(h: i64) -> Value {
    #[cfg(test)]
    OUTSTANDING.with(|n| n.set(n.get() - 1));
    *unsafe { Box::from_raw(h as *mut Value) }
}

fn held<'a>(h: i64) -> &'a Value {
    unsafe { &*(h as *const Value) }
}

fn held_array<'a>(h: i64) -> &'a mut Vec<Value> {
    match unsafe { &mut *(h as *mut Value) } {
        Value::Array(items) => items,
        _ => unreachable!("the lowering collects into an array it made"),
    }
}

fn text<'a>(ptr: i64, len: i64) -> &'a str {
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    std::str::from_utf8(bytes).expect("the lowering embeds only utf-8 text")
}

fn declared<'a>(decl: i64) -> &'a str {
    unsafe { &(*(decl as *const Declared)).0 }
}

fn values(ptr: i64, n: i64) -> Vec<Value> {
    if n == 0 {
        return Vec::new();
    }
    let hs = unsafe { std::slice::from_raw_parts(ptr as *const i64, n as usize) };
    hs.iter().map(|&h| held(h).clone()).collect()
}

fn session<'a>(ctx: *mut CallState) -> (&'a mut Interpreter, u32) {
    let state = unsafe { &*ctx };
    (unsafe { &mut *state.interp }, state.depth as u32)
}

fn settle(ctx: *mut CallState, ran: Result<Value, String>) -> i64 {
    match ran {
        Ok(v) => boxed(v),
        Err(e) => {
            fail_with(ctx, e);
            0
        }
    }
}

fn done(ctx: *mut CallState, ran: Result<(), String>) -> i64 {
    match ran {
        Ok(()) => 1,
        Err(e) => {
            fail_with(ctx, e);
            0
        }
    }
}

fn statement<'a>(stmt: i64) -> &'a Stmt {
    unsafe { &*(stmt as *const Stmt) }
}

extern "C" fn boolean(b: i64) -> i64 {
    boxed(Value::Bool(b != 0))
}

extern "C" fn void() -> i64 {
    boxed(Value::Void)
}

extern "C" fn release(h: i64) -> i64 {
    if h != 0 {
        drop(unboxed(h));
    }
    0
}

extern "C" fn duplicate(h: i64) -> i64 {
    boxed(held(h).clone())
}

extern "C" fn truthy(h: i64) -> i64 {
    held(h).truthy() as i64
}

extern "C" fn binop(ctx: *mut CallState, op: i64, a: i64, b: i64) -> i64 {
    let (interp, depth) = session(ctx);
    settle(ctx, interp.binop_values(&OPS[op as usize], held(a).clone(), held(b).clone(), depth))
}

extern "C" fn unop(ctx: *mut CallState, op: i64, a: i64) -> i64 {
    let (interp, depth) = session(ctx);
    settle(ctx, interp.unop_value(&OPS[op as usize], held(a).clone(), depth))
}

extern "C" fn index(ctx: *mut CallState, a: i64, i: i64) -> i64 {
    let (interp, _) = session(ctx);
    settle(ctx, interp.index_values(held(a), held(i)))
}

extern "C" fn field(ctx: *mut CallState, t: i64, ptr: i64, len: i64) -> i64 {
    let (interp, _) = session(ctx);
    settle(ctx, interp.field_value(held(t).clone(), text(ptr, len)))
}

extern "C" fn range(ctx: *mut CallState, a: i64, b: i64) -> i64 {
    let (interp, _) = session(ctx);
    settle(ctx, interp.range_values(held(a), held(b)))
}

extern "C" fn is_kind(h: i64, ptr: i64, len: i64) -> i64 {
    boxed(Value::Bool(value_is_kind(held(h), text(ptr, len))))
}

extern "C" fn ident(ctx: *mut CallState, ptr: i64, len: i64) -> i64 {
    let (interp, _) = session(ctx);
    settle(ctx, interp.ident_value(text(ptr, len)))
}

extern "C" fn read(ctx: *mut CallState, h: i64, ptr: i64, len: i64) -> i64 {
    match h {
        0 => ident(ctx, ptr, len),
        bound => duplicate(bound),
    }
}

extern "C" fn method(ctx: *mut CallState, recv: i64, ptr: i64, len: i64, args: i64, n: i64) -> i64 {
    let (interp, depth) = session(ctx);
    settle(ctx, interp.method_values(held(recv).clone(), text(ptr, len), values(args, n), depth))
}

extern "C" fn path(ctx: *mut CallState, ptr: i64, len: i64, args: i64, n: i64) -> i64 {
    let (interp, depth) = session(ctx);
    let segments: Vec<String> = text(ptr, len).split('\0').map(str::to_string).collect();
    settle(ctx, interp.call_path_values(&segments, values(args, n), depth))
}

extern "C" fn array(args: i64, n: i64) -> i64 {
    boxed(Value::Array(values(args, n)))
}

extern "C" fn structure(ptr: i64, len: i64, args: i64, n: i64) -> i64 {
    let fields: BTreeMap<String, Value> =
        text(ptr, len).split('\0').map(str::to_string).zip(values(args, n)).collect();
    boxed(Value::Struct(Rc::new(RefCell::new(fields))))
}

extern "C" fn complex(ctx: *mut CallState, re: i64, im: i64) -> i64 {
    settle(ctx, make_complex(held(re).clone(), held(im).clone()))
}

extern "C" fn evaluate(ctx: *mut CallState, expr: i64) -> i64 {
    let (interp, depth) = session(ctx);
    settle(ctx, interp.eval_expr(unsafe { &*(expr as *const Expr) }, depth))
}

extern "C" fn bind(ctx: *mut CallState, ptr: i64, len: i64, decl: i64, val: i64) -> i64 {
    let (interp, _) = session(ctx);
    settle(ctx, interp.bound_value(text(ptr, len), Some(declared(decl)), unboxed(val)))
}

extern "C" fn assign(ctx: *mut CallState, ptr: i64, len: i64, decl: i64, val: i64) -> i64 {
    let (interp, _) = session(ctx);
    let name = text(ptr, len);
    let ran = match decl {
        INHERITED => interp.assigned_value(name, unboxed(val)),
        typed => interp.reassigned_value(name, declared(typed), unboxed(val)),
    };
    settle(ctx, ran)
}

fn bound_locals(ptr: i64, len: i64, handles: i64, n: i64) -> Vec<(String, Value)> {
    let slots: &[i64] = match n {
        0 => &[],
        _ => unsafe { std::slice::from_raw_parts(handles as *const i64, n as usize) },
    };
    text(ptr, len)
        .split('\0')
        .zip(slots)
        .filter(|(_, h)| **h != 0)
        .map(|(name, &h)| (name.to_string(), held(h).clone()))
        .collect()
}

extern "C" fn closure(ctx: *mut CallState, expr: i64, ptr: i64, len: i64, handles: i64, n: i64) -> i64 {
    let (interp, _) = session(ctx);
    let Expr::Lambda(def) = (unsafe { &*(expr as *const Expr) }) else {
        unreachable!("the lowering passes only a closure")
    };
    boxed(interp.closure_value(def.clone(), bound_locals(ptr, len, handles, n)))
}

extern "C" fn through(ctx: *mut CallState, expr: i64, ptr: i64, len: i64, handles: i64, n: i64) -> i64 {
    let (interp, depth) = session(ctx);
    let expr = unsafe { &*(expr as *const Expr) };
    settle(ctx, interp.eval_with_locals(expr, bound_locals(ptr, len, handles, n), depth))
}

extern "C" fn direct(ctx: *mut CallState, ptr: i64, len: i64, n: i64) -> i64 {
    let state = unsafe { &*ctx };
    let (jit, interp) = unsafe { (&*state.jit, &*state.interp) };
    jit.direct_target(interp, text(ptr, len), n as usize).map_or(0, |f| f as i64)
}

extern "C" fn exec(ctx: *mut CallState, stmt: i64) -> i64 {
    let (interp, depth) = session(ctx);
    done(ctx, interp.exec_stmt(statement(stmt), depth).map(drop))
}

extern "C" fn save_frame(ctx: *mut CallState) -> i64 {
    let (interp, _) = session(ctx);
    Box::into_raw(Box::new(interp.save_frame())) as i64
}

extern "C" fn restore_frame(ctx: *mut CallState, frame: i64) -> i64 {
    let (interp, _) = session(ctx);
    interp.restore_frame(*unsafe { Box::from_raw(frame as *mut Frame) });
    0
}

extern "C" fn set_field(ctx: *mut CallState, target: i64, ptr: i64, len: i64, val: i64) -> i64 {
    let (interp, _) = session(ctx);
    done(ctx, interp.set_field(held(target).clone(), text(ptr, len), unboxed(val)))
}

extern "C" fn slot(ctx: *mut CallState, h: i64) -> i64 {
    match index_slot(held(h)) {
        Ok(i) => i,
        Err(e) => {
            fail_with(ctx, e);
            0
        }
    }
}

extern "C" fn own_root(ctx: *mut CallState, h: i64, ptr: i64, len: i64) -> i64 {
    match h {
        0 => {
            let (interp, _) = session(ctx);
            settle(ctx, interp.assignable_variable(text(ptr, len)))
        }
        bound => bound,
    }
}

extern "C" fn store_at(ctx: *mut CallState, root: i64, slots: i64, n: i64, val: i64) -> i64 {
    let indices = unsafe { std::slice::from_raw_parts(slots as *const i64, n as usize) };
    let root = unsafe { &mut *(root as *mut Value) };
    done(ctx, assign_at(root, indices, unboxed(val)))
}

extern "C" fn write_cell(ctx: *mut CallState, stmt: i64, val: i64) -> i64 {
    let (interp, _) = session(ctx);
    let Stmt::CellAssign { block, table, cell, .. } = statement(stmt) else {
        unreachable!("the lowering passes only a cell assignment")
    };
    done(ctx, interp.write_cell(block.as_deref(), table, *cell, unboxed(val)))
}

extern "C" fn imaginary(ctx: *mut CallState, h: i64, ptr: i64, len: i64) -> i64 {
    let (interp, _) = session(ctx);
    match interp.imaginary_unit() {
        Some(unit) => settle(ctx, unit),
        None => read(ctx, h, ptr, len),
    }
}

extern "C" fn param(ctx: *mut CallState, ptr: i64, len: i64, decl: i64, val: i64) -> i64 {
    let (interp, _) = session(ctx);
    let (owner, param) = text(ptr, len).split_once('\0').expect("a parameter is named with its function");
    let owner = (!owner.is_empty()).then_some(owner);
    settle(ctx, interp.bound_parameter(owner, param, declared(decl), unboxed(val)))
}

extern "C" fn returned(ctx: *mut CallState, ptr: i64, len: i64, decl: i64, val: i64) -> i64 {
    let (interp, _) = session(ctx);
    let declared = Some(declared(decl).to_string());
    settle(ctx, interp.apply_return_annotation(&declared, unboxed(val), text(ptr, len)))
}

extern "C" fn count(ctx: *mut CallState, h: i64) -> i64 {
    match iteration_items(held(h)) {
        Ok(items) => items.len() as i64,
        Err(e) => {
            fail_with(ctx, e);
            -1
        }
    }
}

extern "C" fn item(h: i64, i: i64) -> i64 {
    let items = iteration_items(held(h)).expect("the loop counted its items first");
    boxed(items[i as usize].clone())
}

extern "C" fn array_len(ctx: *mut CallState, h: i64, ptr: i64, len: i64) -> i64 {
    match held(h) {
        Value::Array(items) => items.len() as i64,
        _ => {
            fail_with(ctx, format!("{} first argument must be an array", text(ptr, len)));
            -1
        }
    }
}

extern "C" fn array_new() -> i64 {
    boxed(Value::Array(Vec::new()))
}

extern "C" fn array_push(out: i64, v: i64) -> i64 {
    held_array(out).push(unboxed(v));
    0
}

extern "C" fn array_spread(out: i64, v: i64) -> i64 {
    let items = held_array(out);
    match unboxed(v) {
        Value::Array(inner) => items.extend(inner),
        Value::Void => {}
        other => items.push(other),
    }
    0
}

extern "C" fn snapshot(h: i64) -> i64 {
    match h {
        0 => 0,
        _ => boxed(held(h).clone()),
    }
}

extern "C" fn refuse(ctx: *mut CallState, ptr: i64, len: i64) -> i64 {
    fail_with(ctx, text(ptr, len).to_string());
    0
}

extern "C" fn sort_by_keys(ctx: *mut CallState, items: i64, keys: i64) -> i64 {
    let (Value::Array(items), Value::Array(keys)) = (held(items).clone(), held(keys).clone()) else {
        unreachable!("the lowering sorts an array by an array of its keys")
    };
    settle(ctx, sorted_by_keys(items, keys).map(Value::Array))
}

pub fn symbols() -> Vec<RtSym> {
    let int = |name: &'static str, ptr: *const u8, int_params: usize| RtSym {
        name,
        ptr,
        int_params,
        float_params: 0,
        returns_int: true,
    };
    vec![
        int("acord_dyn_bool", boolean as *const u8, 1),
        int("acord_dyn_void", void as *const u8, 0),
        int("acord_dyn_drop", release as *const u8, 1),
        int("acord_dyn_clone", duplicate as *const u8, 1),
        int("acord_dyn_truthy", truthy as *const u8, 1),
        int("acord_dyn_binop", binop as *const u8, 4),
        int("acord_dyn_unop", unop as *const u8, 3),
        int("acord_dyn_index", index as *const u8, 3),
        int("acord_dyn_field", field as *const u8, 4),
        int("acord_dyn_range", range as *const u8, 3),
        int("acord_dyn_is", is_kind as *const u8, 3),
        int("acord_dyn_ident", ident as *const u8, 3),
        int("acord_dyn_read", read as *const u8, 4),
        int("acord_dyn_method", method as *const u8, 6),
        int("acord_dyn_path", path as *const u8, 5),
        int("acord_dyn_array", array as *const u8, 2),
        int("acord_dyn_struct", structure as *const u8, 4),
        int("acord_dyn_complex", complex as *const u8, 3),
        int("acord_dyn_eval", evaluate as *const u8, 2),
        int("acord_dyn_bind", bind as *const u8, 5),
        int("acord_dyn_assign", assign as *const u8, 5),
        int("acord_dyn_closure", closure as *const u8, 6),
        int("acord_dyn_direct", direct as *const u8, 4),
        int("acord_dyn_through", through as *const u8, 6),
        int("acord_dyn_exec", exec as *const u8, 2),
        int("acord_dyn_save_frame", save_frame as *const u8, 1),
        int("acord_dyn_restore_frame", restore_frame as *const u8, 2),
        int("acord_dyn_set_field", set_field as *const u8, 5),
        int("acord_dyn_slot", slot as *const u8, 2),
        int("acord_dyn_own_root", own_root as *const u8, 4),
        int("acord_dyn_store_at", store_at as *const u8, 5),
        int("acord_dyn_write_cell", write_cell as *const u8, 3),
        int("acord_dyn_imaginary", imaginary as *const u8, 4),
        int("acord_dyn_param", param as *const u8, 5),
        int("acord_dyn_returned", returned as *const u8, 5),
        int("acord_dyn_count", count as *const u8, 2),
        int("acord_dyn_item", item as *const u8, 2),
        int("acord_dyn_array_len", array_len as *const u8, 4),
        int("acord_dyn_array_new", array_new as *const u8, 0),
        int("acord_dyn_array_push", array_push as *const u8, 2),
        int("acord_dyn_array_spread", array_spread as *const u8, 2),
        int("acord_dyn_snapshot", snapshot as *const u8, 1),
        int("acord_dyn_refuse", refuse as *const u8, 3),
        int("acord_dyn_sort_by_keys", sort_by_keys as *const u8, 3),
    ]
}
