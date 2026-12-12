use rustc_hash::FxHashMap as HashMap;

use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::ir::{types, Function, Inst, InstBuilder, InstructionData, Opcode, Type, Value, ValueDef};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Extend {
    opcode: Opcode,
    ty: Type,
}

enum Uses {
    Extended(Extend, Vec<Inst>),
    Other,
}

pub(crate) fn widen_extended_loads(func: &mut Function) -> usize {
    let uses = extend_uses(func);
    let mut widened = 0;
    for (load, uses) in uses {
        let Uses::Extended(extend, extends) = uses else { continue };
        widen(func, load, extend, &extends);
        widened += 1;
    }
    widened
}

fn narrow_load(func: &Function, value: Value) -> Option<Inst> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(func.dfg.resolve_aliases(value)) else { return None };
    let InstructionData::Load { opcode: Opcode::Load, .. } = func.dfg.insts[inst] else { return None };
    [types::I8, types::I16, types::I32].contains(&func.dfg.value_type(func.dfg.first_result(inst))).then_some(inst)
}

fn extend_of(func: &Function, inst: Inst) -> Option<Extend> {
    match func.dfg.insts[inst] {
        InstructionData::Unary { opcode: opcode @ (Opcode::Uextend | Opcode::Sextend), .. } => {
            let ty = func.dfg.value_type(func.dfg.first_result(inst));
            [types::I16, types::I32, types::I64].contains(&ty).then_some(Extend { opcode, ty })
        }
        _ => None,
    }
}

fn extend_uses(func: &Function) -> HashMap<Inst, Uses> {
    let mut uses: HashMap<Inst, Uses> = HashMap::default();
    for block in func.layout.blocks() {
        for inst in func.layout.block_insts(block) {
            let extend = extend_of(func, inst);
            for value in func.dfg.inst_values(inst) {
                let Some(load) = narrow_load(func, value) else { continue };
                let entry = uses.entry(load).or_insert(match extend {
                    Some(extend) => Uses::Extended(extend, Vec::new()),
                    None => Uses::Other,
                });
                match (entry, extend) {
                    (Uses::Extended(seen, extends), Some(extend)) if *seen == extend => extends.push(inst),
                    (entry, _) => *entry = Uses::Other,
                }
            }
        }
    }
    uses
}

fn extending(opcode: Opcode, narrow: Type) -> Opcode {
    match (opcode, narrow) {
        (Opcode::Uextend, types::I8) => Opcode::Uload8,
        (Opcode::Sextend, types::I8) => Opcode::Sload8,
        (Opcode::Uextend, types::I16) => Opcode::Uload16,
        (Opcode::Sextend, types::I16) => Opcode::Sload16,
        (Opcode::Uextend, types::I32) => Opcode::Uload32,
        (Opcode::Sextend, types::I32) => Opcode::Sload32,
        _ => unreachable!("a narrow load is eight, sixteen or thirty-two bits"),
    }
}

fn widen(func: &mut Function, load: Inst, extend: Extend, extends: &[Inst]) {
    let InstructionData::Load { arg, flags, offset, .. } = func.dfg.insts[load] else {
        unreachable!("a widened load is a load")
    };
    let narrow = func.dfg.value_type(func.dfg.first_result(load));
    let opcode = extending(extend.opcode, narrow);
    let wide = FuncCursor::new(func).at_inst(load).ins().Load(opcode, extend.ty, flags, offset, arg).0;
    let value = func.dfg.first_result(wide);
    func.layout.remove_inst(load);
    for &inst in extends {
        let result = func.dfg.first_result(inst);
        func.layout.remove_inst(inst);
        func.dfg.clear_results(inst);
        func.dfg.change_to_alias(result, value);
    }
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::ir::{Function, Opcode};
    use cranelift_codegen::settings;
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::widen_extended_loads;

    fn answer(func: &Function) -> i64 {
        let mut store = FunctionStore::default();
        store.add(func.name.to_string(), func);
        let mut interpreter = Interpreter::new(InterpreterState::default().with_function_store(store));
        match interpreter.call_by_name(&func.name.to_string(), &[]).expect("the function runs in the interpreter") {
            ControlFlow::Return(results) => match results[0] {
                DataValue::I64(value) => value,
                ref other => panic!("an i64 result, got {other:?}"),
            },
            _ => panic!("the function returns"),
        }
    }

    fn opcodes(func: &Function, wanted: Opcode) -> usize {
        func.layout
            .blocks()
            .flat_map(|block| func.layout.block_insts(block))
            .filter(|&inst| func.dfg.insts[inst].opcode() == wanted)
            .count()
    }

    fn widened(second_use: &str) -> (usize, usize, usize, i64) {
        let text = format!(
            "
function u0:0() -> i64 {{
    ss0 = explicit_slot 8

block0:
    v0 = iconst.i8 -3
    v1 = stack_addr.i64 ss0
    store notrap v0, v1
    v2 = load.i8 notrap v1
    v3 = sextend.i64 v2
    v4 = {second_use} v2
    v5 = iadd v3, v4
    return v5
}}
"
        );
        let mut func = cranelift_reader::parse_functions(&text).expect("the test's CLIF parses").remove(0);
        let before = answer(&func);
        let count = widen_extended_loads(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function with its loads widened passes the verifier");
        let after = answer(&func);
        assert_eq!(after, before, "a widened load reads the same value");
        (count, opcodes(&func, Opcode::Sload8), opcodes(&func, Opcode::Sextend), after)
    }

    fn read_through(extend: &str, back: &str) -> (usize, usize, i64) {
        let text = format!(
            "
function u0:0() -> i64 {{
    ss0 = explicit_slot 8

block0:
    v0 = iconst.i8 -3
    v1 = stack_addr.i64 ss0
    store notrap v0, v1
    v2 = load.i8 notrap v1
    v3 = {extend} v2
    v4 = {back} v3
    return v4
}}
"
        );
        let mut func = cranelift_reader::parse_functions(&text).expect("the test's CLIF parses").remove(0);
        let count = widen_extended_loads(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function with its loads widened passes the verifier");
        (count, opcodes(&func, Opcode::Sload8), answer(&func))
    }

    #[test]
    fn a_byte_extended_to_sixty_four_bits_is_read_extended_and_one_extended_to_a_hundred_and_twenty_eight_is_not() {
        assert_eq!(read_through("sextend.i64", "bnot"), (1, 1, 2), "sixty-four bits is the widest extending load");
        assert_eq!(read_through("sextend.i128", "ireduce.i64"), (0, 0, -3), "no load extends to a hundred and twenty-eight bits");
    }

    #[test]
    fn a_byte_read_only_through_one_sign_extension_is_a_sign_extending_load_and_one_also_read_otherwise_is_not() {
        assert_eq!(widened("sextend.i64"), (1, 1, 0, -6), "both uses extend the byte by its sign to sixty-four bits");
        assert_eq!(widened("uextend.i64"), (0, 0, 1, 250), "one use extends the byte by its sign and the other with zeros");
    }
}
