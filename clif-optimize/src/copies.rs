use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{
    BlockArg, BlockCall, ExternalName, Function, Inst, InstBuilder, InstructionData, LibCall, MemFlagsData, Opcode, Type, Value,
    ValueDef, types,
};

const SMALL_COPY: i64 = 64;
const SMALL_COMPARE: i64 = 16;

#[derive(Clone, Copy)]
enum Copy {
    Bytes { to: Value, from: Value },
    Fill { to: Value, byte: Value },
}

pub(crate) fn expand_small_copies(func: &mut Function) -> usize {
    let mut found: Vec<(Inst, Copy, i64)> = Vec::new();
    for block in func.layout.blocks() {
        for inst in func.layout.block_insts(block) {
            if let Some(copy) = small_copy(func, inst) {
                found.push(copy);
            }
        }
    }
    for &(inst, copy, bytes) in &found {
        expand(func, inst, copy, bytes);
    }
    found.len()
}

fn library_try_call(func: &Function, inst: Inst) -> bool {
    let InstructionData::TryCall { func_ref, .. } = func.dfg.insts[inst] else { return false };
    matches!(func.dfg.ext_funcs[func_ref].name, ExternalName::LibCall(_))
}

fn plain_call(func: &mut Function, inst: Inst) {
    let InstructionData::TryCall { func_ref, exception, .. } = func.dfg.insts[inst] else {
        unreachable!("a library try_call is a try_call")
    };
    let args: Vec<Value> = func.dfg.inst_args(inst).to_vec();
    let normal = *func.dfg.exception_tables[exception].normal_return();
    let call = FuncCursor::new(func).at_inst(inst).ins().call(func_ref, &args);
    let results: Vec<Value> = func.dfg.inst_results(call).to_vec();
    let target = normal.block(&func.dfg.value_lists);
    let passed: Vec<BlockArg> = normal
        .args(&func.dfg.value_lists)
        .map(|arg| match arg {
            BlockArg::TryCallRet(at) => BlockArg::Value(results[at as usize]),
            BlockArg::Value(value) => BlockArg::Value(value),
            BlockArg::TryCallExn(_) => unreachable!("a normal return carries no exception payload"),
        })
        .collect();
    let destination = BlockCall::new(target, passed, &mut func.dfg.value_lists);
    func.dfg.insts[inst] = InstructionData::Jump { opcode: Opcode::Jump, destination };
}

pub(crate) fn plain_library_calls(func: &mut Function) -> usize {
    let found: Vec<Inst> = func
        .layout
        .blocks()
        .filter_map(|block| func.layout.last_inst(block))
        .filter(|&inst| library_try_call(func, inst))
        .collect();
    for &inst in &found {
        plain_call(func, inst);
    }
    found.len()
}

fn constant(func: &Function, value: Value) -> Option<i64> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(func.dfg.resolve_aliases(value)) else { return None };
    match func.dfg.insts[inst] {
        InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
        _ => None,
    }
}

fn small_copy(func: &Function, inst: Inst) -> Option<(Inst, Copy, i64)> {
    let InstructionData::Call { opcode: Opcode::Call, func_ref, .. } = func.dfg.insts[inst] else { return None };
    let ExternalName::LibCall(libcall) = func.dfg.ext_funcs[func_ref].name else { return None };
    let &[to, second, bytes] = func.dfg.inst_args(inst) else { return None };
    let copy = match libcall {
        LibCall::Memcpy | LibCall::Memmove => Copy::Bytes { to, from: second },
        LibCall::Memset => Copy::Fill { to, byte: second },
        _ => return None,
    };
    let bytes = constant(func, bytes)?;
    (0..=SMALL_COPY).contains(&bytes).then_some((inst, copy, bytes))
}

fn tested_for_zero_only(func: &Function, value: Value) -> bool {
    func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).all(|inst| {
        if !func.dfg.inst_args(inst).contains(&value) {
            return true;
        }
        match func.dfg.insts[inst] {
            InstructionData::IntCompare { opcode: Opcode::Icmp, cond: IntCC::Equal | IntCC::NotEqual, args: [a, b] } => {
                (a == value && constant(func, b) == Some(0)) || (b == value && constant(func, a) == Some(0))
            }
            _ => false,
        }
    })
}

fn small_compare(func: &Function, inst: Inst) -> Option<(Inst, i64)> {
    let InstructionData::Call { opcode: Opcode::Call, func_ref, .. } = func.dfg.insts[inst] else { return None };
    if func.dfg.ext_funcs[func_ref].name != ExternalName::LibCall(LibCall::Memcmp) {
        return None;
    }
    let &[_, _, bytes] = func.dfg.inst_args(inst) else { return None };
    let bytes = constant(func, bytes)?;
    let result = func.dfg.first_result(inst);
    ((0..=SMALL_COMPARE).contains(&bytes) && tested_for_zero_only(func, result)).then_some((inst, bytes))
}

fn expand_compare(func: &mut Function, inst: Inst, bytes: i64) {
    let flags = MemFlagsData::new().with_notrap();
    let &[left, right, _] = func.dfg.inst_args(inst) else { unreachable!("memcmp takes two pointers and a length") };
    let result = func.dfg.first_result(inst);
    let ty = func.dfg.value_type(result);
    let mut cursor = FuncCursor::new(func).at_inst(inst);
    let mut unequal: Option<Value> = None;
    for (offset, piece) in pieces(bytes) {
        let a = cursor.ins().load(piece, flags, left, offset);
        let b = cursor.ins().load(piece, flags, right, offset);
        let apart = cursor.ins().icmp(IntCC::NotEqual, a, b);
        unequal = Some(match unequal {
            Some(before) => cursor.ins().bor(before, apart),
            None => apart,
        });
    }
    let answer = match unequal {
        Some(unequal) => cursor.ins().uextend(ty, unequal),
        None => cursor.ins().iconst(ty, 0),
    };
    func.layout.remove_inst(inst);
    func.dfg.clear_results(inst);
    func.dfg.change_to_alias(result, answer);
}

pub(crate) fn expand_small_compares(func: &mut Function) -> usize {
    let found: Vec<(Inst, i64)> = func
        .layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .filter_map(|inst| small_compare(func, inst))
        .collect();
    for &(inst, bytes) in &found {
        expand_compare(func, inst, bytes);
    }
    found.len()
}

fn pieces(bytes: i64) -> Vec<(i32, Type)> {
    let mut pieces = Vec::new();
    let mut offset = 0;
    for ty in [types::I64, types::I32, types::I16, types::I8] {
        let width = i64::from(ty.bytes());
        while bytes - offset >= width {
            pieces.push((offset as i32, ty));
            offset += width;
        }
    }
    pieces
}

fn expand(func: &mut Function, inst: Inst, copy: Copy, bytes: i64) {
    let flags = MemFlagsData::new().with_notrap();
    let pieces = pieces(bytes);
    let mut cursor = FuncCursor::new(func).at_inst(inst);
    let to = match copy {
        Copy::Bytes { to, from } => {
            let values: Vec<Value> = pieces.iter().map(|&(offset, ty)| cursor.ins().load(ty, flags, from, offset)).collect();
            for (&(offset, _), value) in pieces.iter().zip(values) {
                cursor.ins().store(flags, value, to, offset);
            }
            to
        }
        Copy::Fill { to, byte } => {
            let low = match cursor.func.dfg.value_type(byte) {
                types::I8 => byte,
                _ => cursor.ins().ireduce(types::I8, byte),
            };
            let wide = cursor.ins().uextend(types::I64, low);
            let ones = cursor.ins().iconst(types::I64, 0x0101_0101_0101_0101);
            let filled = cursor.ins().imul(wide, ones);
            for &(offset, ty) in &pieces {
                let value = match ty {
                    types::I64 => filled,
                    _ => cursor.ins().ireduce(ty, filled),
                };
                cursor.ins().store(flags, value, to, offset);
            }
            to
        }
    };
    let results = func.dfg.inst_results(inst).to_vec();
    func.layout.remove_inst(inst);
    func.dfg.clear_results(inst);
    for result in results {
        func.dfg.change_to_alias(result, to);
    }
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::ir::Function;
    use cranelift_codegen::settings;
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::{expand_small_compares, expand_small_copies, plain_library_calls};

    fn answer(func: &Function) -> i64 {
        let mut store = FunctionStore::default();
        store.add(func.name.to_string(), func);
        let mut interpreter = Interpreter::new(InterpreterState::default().with_function_store(store));
        match interpreter.call_by_name(&func.name.to_string(), &[DataValue::I64(12)]).expect("the function runs in the interpreter") {
            ControlFlow::Return(results) => match results[0] {
                DataValue::I64(value) => value,
                ref other => panic!("an i64 result, got {other:?}"),
            },
            _ => panic!("the function returns"),
        }
    }

    fn calls(func: &Function) -> usize {
        func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).filter(|&inst| func.dfg.insts[inst].opcode().is_call()).count()
    }

    fn moved(length: &str) -> (usize, usize) {
        let text = format!(
            "
function u0:0(i64) -> i64 {{
    ss0 = explicit_slot 16
    sig0 = (i64, i64, i64) -> i64 system_v
    fn0 = %Memmove sig0

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    v2 = iconst.i64 0x0706050403020100
    store v2, v1
    v3 = iconst.i64 0x0f0e0d0c0b0a0908
    store v3, v1+8
    v4 = iconst.i64 4
    v5 = iadd v1, v4
    v6 = iconst.i64 12
    v7 = call fn0(v5, v1, {length})
    v8 = load.i64 v7+4
    return v8
}}
"
        );
        let mut func = cranelift_reader::parse_functions(&text).expect("the test's CLIF parses").remove(0);
        let count = expand_small_copies(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function with expanded copies passes the verifier");
        (count, calls(&func))
    }

    fn caught(callee: &str) -> (usize, usize, usize) {
        let text = format!(
            "
function u0:0(i64) -> i64 {{
    ss0 = explicit_slot 16
    sig0 = (i64, i64, i64) -> i64 system_v
    fn0 = {callee} sig0

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    v2 = iconst.i64 0x0706050403020100
    store v2, v1
    v4 = iconst.i64 8
    v5 = iadd v1, v4
    try_call fn0(v5, v1, v4), sig0, block1(ret0), [ default: block2(exn0) ]

block1(v6: i64):
    v7 = load.i64 v6
    return v7

block2(v8: i64) cold:
    trap user2
}}
"
        );
        let mut func = cranelift_reader::parse_functions(&text).expect("the test's CLIF parses").remove(0);
        let plain = plain_library_calls(&mut func);
        let expanded = expand_small_copies(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function with its library calls made plain passes the verifier");
        (plain, expanded, calls(&func))
    }

    fn compared(length: i64, test: &str) -> (usize, usize, Option<i64>) {
        let text = format!(
            "
function u0:0(i64) -> i64 {{
    ss0 = explicit_slot 16
    ss1 = explicit_slot 16
    sig0 = (i64, i64, i64) -> i32 system_v
    fn0 = %Memcmp sig0

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    v2 = stack_addr.i64 ss1
    v3 = iconst.i64 0x0706050403020100
    store v3, v1
    store v3, v2
    v4 = iconst.i64 0x0f0e0d0c0b0a0908
    store v4, v1+8
    v5 = iconst.i64 0x0f0e0d0c0b0aff08
    store v5, v2+8
    v6 = iconst.i64 {length}
    v7 = call fn0(v1, v2, v6)
    v8 = iconst.i32 0
    v9 = icmp {test} v7, v8
    v10 = uextend.i64 v9
    return v10
}}
"
        );
        let mut func = cranelift_reader::parse_functions(&text).expect("the test's CLIF parses").remove(0);
        let count = expand_small_compares(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function with expanded compares passes the verifier");
        let calls = calls(&func);
        (count, calls, (calls == 0).then(|| answer(&func)))
    }

    #[test]
    fn a_byte_compare_of_a_known_small_length_tested_for_equality_is_loads_and_one_whose_order_is_read_stays_a_call() {
        assert_eq!(compared(9, "eq"), (1, 0, Some(1)), "the first nine bytes are the same");
        assert_eq!(compared(10, "eq"), (1, 0, Some(0)), "the tenth byte differs");
        assert_eq!(compared(10, "ne"), (1, 0, Some(1)), "the tenth byte differs, so the compare is not zero");
        assert_eq!(compared(10, "slt"), (0, 1, None), "which side is smaller is the call's to say");
    }

    #[test]
    fn a_library_copy_inside_a_cleanup_scope_is_a_plain_copy_and_a_call_that_may_unwind_keeps_its_handler() {
        assert_eq!(caught("%Memcpy"), (1, 1, 0), "memcpy never unwinds, so its eight bytes are a load and a store");
        assert_eq!(caught("u0:7"), (0, 0, 1), "a Rust function may unwind into the handler");
    }

    #[test]
    fn a_move_of_a_known_small_length_becomes_loads_then_stores_and_one_of_a_length_it_is_given_stays_a_call() {
        assert_eq!(moved("v6"), (1, 0), "twelve bytes known before the call are moved without it");
        assert_eq!(moved("v0"), (0, 1), "a length passed in stays the call's to read");
    }

    #[test]
    fn overlapping_bytes_move_whole_as_memmove_moves_them() {
        let text = "
function u0:0(i64) -> i64 {
    ss0 = explicit_slot 16
    sig0 = (i64, i64, i64) -> i64 system_v
    fn0 = %Memmove sig0

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    v2 = iconst.i64 0x0706050403020100
    store v2, v1
    v3 = iconst.i64 0x0f0e0d0c0b0a0908
    store v3, v1+8
    v4 = iconst.i64 4
    v5 = iadd v1, v4
    v6 = iconst.i64 12
    v7 = call fn0(v5, v1, v6)
    v8 = load.i64 v7+4
    return v8
}
";
        let mut func = cranelift_reader::parse_functions(text).expect("the test's CLIF parses").remove(0);
        expand_small_copies(&mut func);
        assert_eq!(answer(&func), 0x0b0a_0908_0706_0504, "bytes 8 to 15 hold what bytes 4 to 11 held before the move");
    }
}
