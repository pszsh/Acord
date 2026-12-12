use rustc_hash::FxHashMap as HashMap;

use cranelift_codegen::ir::immediates::{Ieee32, Ieee64, Imm64};
use cranelift_codegen::ir::{
    types, ExtFuncData, ExternalName, FuncRef, Function, GlobalValue, GlobalValueData, Inst, InstructionData, Opcode, SigRef, Type,
    UserExternalName, Value, ValueDef,
};

const FUNCTIONS: u32 = 0;
const DATA: u32 = 1;
const POINTER_BYTES: u64 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Symbol {
    pub namespace: u32,
    pub index: u32,
    pub colocated: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pointer {
    pub offset: u32,
    pub target: Option<(Symbol, i64)>,
}

#[derive(Clone, Debug, Default)]
pub struct Constant {
    pub bytes: Vec<u8>,
    pub pointers: Vec<Pointer>,
}

pub type Constants = HashMap<u32, Constant>;

enum Read {
    Bits(u64),
    Address(Symbol, i64),
}

fn data_index(func: &Function, gv: GlobalValue) -> Option<(u32, i64)> {
    let GlobalValueData::Symbol { name: ExternalName::User(name), offset, tls: false, .. } = func.global_values[gv] else { return None };
    let UserExternalName { namespace, index } = func.params.user_named_funcs()[name];
    (namespace == DATA).then_some((index, offset.bits()))
}

fn constant_of(func: &Function, value: Value) -> Option<i64> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(func.dfg.resolve_aliases(value)) else { return None };
    match func.dfg.insts[inst] {
        InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
        _ => None,
    }
}

fn located(func: &Function, address: Value) -> Option<(u32, i64)> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(func.dfg.resolve_aliases(address)) else { return None };
    match func.dfg.insts[inst] {
        InstructionData::UnaryGlobalValue { opcode: Opcode::SymbolValue, global_value } => data_index(func, global_value),
        InstructionData::Binary { opcode: Opcode::Iadd, args: [a, b] } => match (constant_of(func, a), constant_of(func, b)) {
            (_, Some(k)) => located(func, a).map(|(index, at)| (index, at.wrapping_add(k))),
            (Some(k), _) => located(func, b).map(|(index, at)| (index, at.wrapping_add(k))),
            _ => None,
        },
        _ => None,
    }
}

fn width(opcode: Opcode, ty: Type) -> Option<u64> {
    match opcode {
        Opcode::Load if ty.is_int() || ty == types::F32 || ty == types::F64 => Some(u64::from(ty.bytes())),
        Opcode::Uload8 | Opcode::Sload8 => Some(1),
        Opcode::Uload16 | Opcode::Sload16 => Some(2),
        Opcode::Uload32 | Opcode::Sload32 => Some(4),
        _ => None,
    }
}

fn read(constant: &Constant, at: i64, bytes: u64) -> Option<Read> {
    let start = u64::try_from(at).ok()?;
    let end = start.checked_add(bytes)?;
    if end > constant.bytes.len() as u64 || bytes > 8 {
        return None;
    }
    let overlapping: Vec<&Pointer> = constant
        .pointers
        .iter()
        .filter(|pointer| u64::from(pointer.offset) < end && start < u64::from(pointer.offset) + POINTER_BYTES)
        .collect();
    match overlapping.as_slice() {
        [] => {
            let mut bits = 0u64;
            for (shift, &byte) in constant.bytes[start as usize..end as usize].iter().enumerate() {
                bits |= u64::from(byte) << (8 * shift);
            }
            Some(Read::Bits(bits))
        }
        [Pointer { offset, target: Some((symbol, addend)) }] if u64::from(*offset) == start && bytes == POINTER_BYTES => {
            Some(Read::Address(*symbol, *addend))
        }
        _ => None,
    }
}

fn extended(opcode: Opcode, bits: u64, bytes: u64) -> i64 {
    let shift = 64 - 8 * bytes;
    match opcode {
        Opcode::Sload8 | Opcode::Sload16 | Opcode::Sload32 => ((bits << shift) as i64) >> shift,
        _ => bits as i64,
    }
}

fn symbol_value(func: &mut Function, symbol: Symbol, addend: i64) -> GlobalValue {
    let name = func.declare_imported_user_function(UserExternalName { namespace: symbol.namespace, index: symbol.index });
    let data = GlobalValueData::Symbol { name: ExternalName::user(name), offset: Imm64::new(addend), colocated: symbol.colocated, tls: false };
    match func.global_values.iter().find(|(_, existing)| **existing == data) {
        Some((gv, _)) => gv,
        None => func.create_global_value(data),
    }
}

fn fold(func: &mut Function, inst: Inst, constants: &Constants) -> bool {
    let InstructionData::Load { opcode, arg, offset, .. } = func.dfg.insts[inst] else { return false };
    let ty = func.dfg.value_type(func.dfg.first_result(inst));
    let Some(bytes) = width(opcode, ty) else { return false };
    let Some((index, at)) = located(func, arg) else { return false };
    let Some(constant) = constants.get(&index) else { return false };
    match read(constant, at.wrapping_add(i64::from(offset)), bytes) {
        Some(Read::Bits(bits)) => {
            let value = extended(opcode, bits, bytes);
            func.dfg.insts[inst] = match ty {
                types::F32 => InstructionData::UnaryIeee32 { opcode: Opcode::F32const, imm: Ieee32::with_bits(bits as u32) },
                types::F64 => InstructionData::UnaryIeee64 { opcode: Opcode::F64const, imm: Ieee64::with_bits(bits) },
                _ => InstructionData::UnaryImm { opcode: Opcode::Iconst, imm: Imm64::new(value) },
            };
            true
        }
        Some(Read::Address(symbol, addend)) if ty == types::I64 => {
            let gv = symbol_value(func, symbol, addend);
            func.dfg.insts[inst] = InstructionData::UnaryGlobalValue { opcode: Opcode::SymbolValue, global_value: gv };
            true
        }
        _ => false,
    }
}

fn share_symbols(func: &mut Function) -> usize {
    let mut first: Vec<(GlobalValueData, GlobalValue)> = Vec::new();
    let mut same: HashMap<GlobalValue, GlobalValue> = HashMap::default();
    for (gv, data) in func.global_values.iter() {
        match first.iter().find(|(seen, _)| seen == data) {
            Some(&(_, kept)) => {
                same.insert(gv, kept);
            }
            None => first.push((data.clone(), gv)),
        }
    }
    let mut shared = 0;
    for block in func.layout.blocks().collect::<Vec<_>>() {
        for inst in func.layout.block_insts(block).collect::<Vec<_>>() {
            if let InstructionData::UnaryGlobalValue { opcode: Opcode::SymbolValue, global_value } = &mut func.dfg.insts[inst]
                && let Some(&kept) = same.get(global_value)
            {
                *global_value = kept;
                shared += 1;
            }
        }
    }
    shared
}

fn function_at(func: &Function, callee: Value) -> Option<(ExternalName, bool)> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(func.dfg.resolve_aliases(callee)) else { return None };
    let InstructionData::UnaryGlobalValue { opcode: Opcode::SymbolValue, global_value } = func.dfg.insts[inst] else { return None };
    let GlobalValueData::Symbol { name: ExternalName::User(name), offset, colocated, tls: false } = func.global_values[global_value] else {
        return None;
    };
    let named = &func.params.user_named_funcs()[name];
    (named.namespace == FUNCTIONS && offset.bits() == 0).then_some((ExternalName::User(name), colocated))
}

fn import(func: &mut Function, name: ExternalName, signature: SigRef, colocated: bool) -> FuncRef {
    let data = ExtFuncData { name, signature, colocated, patchable: false };
    match func.dfg.ext_funcs.iter().find(|(_, existing)| existing.name == data.name && existing.signature == signature) {
        Some((func_ref, _)) => func_ref,
        None => func.import_function(data),
    }
}

fn direct(func: &mut Function, inst: Inst) -> bool {
    let (sig_ref, exception) = match func.dfg.insts[inst] {
        InstructionData::CallIndirect { opcode: Opcode::CallIndirect, sig_ref, .. } => (sig_ref, None),
        InstructionData::TryCallIndirect { opcode: Opcode::TryCallIndirect, exception, .. } => {
            (func.dfg.exception_tables[exception].signature(), Some(exception))
        }
        _ => return false,
    };
    let operands: Vec<Value> = func.dfg.inst_args(inst).to_vec();
    let Some((name, colocated)) = function_at(func, operands[0]) else { return false };
    let func_ref = import(func, name, sig_ref, colocated);
    let args = cranelift_codegen::ir::ValueList::from_slice(&operands[1..], &mut func.dfg.value_lists);
    func.dfg.insts[inst] = match exception {
        None => InstructionData::Call { opcode: Opcode::Call, args, func_ref },
        Some(exception) => InstructionData::TryCall { opcode: Opcode::TryCall, args, func_ref, exception },
    };
    true
}

pub(crate) fn direct_calls(func: &mut Function) -> usize {
    let indirect: Vec<Inst> = func
        .layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .filter(|&inst| matches!(func.dfg.insts[inst].opcode(), Opcode::CallIndirect | Opcode::TryCallIndirect))
        .collect();
    indirect.into_iter().filter(|&inst| direct(func, inst)).count()
}

pub(crate) fn pointed_functions(func: &Function, constants: &Constants) -> Vec<u32> {
    func.global_values
        .keys()
        .filter_map(|gv| data_index(func, gv))
        .filter_map(|(index, _)| constants.get(&index))
        .flat_map(|constant| constant.pointers.iter())
        .filter_map(|pointer| match pointer.target {
            Some((Symbol { namespace: FUNCTIONS, index, .. }, 0)) => Some(index),
            _ => None,
        })
        .collect()
}

pub(crate) fn fold_constant_loads(func: &mut Function, constants: &Constants) -> usize {
    if constants.is_empty() {
        return 0;
    }
    let loads: Vec<Inst> = func
        .layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .filter(|&inst| matches!(func.dfg.insts[inst], InstructionData::Load { .. }))
        .collect();
    let folded = loads.into_iter().filter(|&inst| fold(func, inst, constants)).count();
    folded + share_symbols(func)
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::ir::{ExternalName, Function, GlobalValue, GlobalValueData, InstructionData, Opcode, UserExternalName};
    use cranelift_codegen::settings;

    use super::{fold_constant_loads, Constant, Constants, Pointer, Symbol};

    const TABLE_HOLDER: u32 = 5;
    const TABLE: Symbol = Symbol { namespace: 1, index: 9, colocated: true };

    fn read_at(load: &str) -> String {
        format!(
            "
function u0:0() -> i64 {{
    gv0 = symbol colocated u1:5
    gv1 = symbol colocated u1:5

block0:
    v0 = symbol_value.i64 gv0
    v1 = iconst.i64 8
    v2 = iadd v0, v1
    v3 = {load} v2
    v4 = symbol_value.i64 gv1
    v5 = iadd v3, v4
    return v5
}}
"
        )
    }

    fn holder() -> Constants {
        let mut bytes = vec![0u8; 24];
        bytes[16..24].copy_from_slice(&0x0102_0304_0506_0708u64.to_le_bytes());
        let pointers = vec![Pointer { offset: 8, target: Some((TABLE, 3)) }];
        Constants::from_iter([(TABLE_HOLDER, Constant { bytes, pointers })])
    }

    fn symbol_named(func: &Function, gv: GlobalValue) -> String {
        let GlobalValueData::Symbol { name: ExternalName::User(name), offset, .. } = func.global_values[gv] else { panic!("a symbol") };
        let UserExternalName { namespace, index } = func.params.user_named_funcs()[name];
        format!("u{namespace}:{index}+{}", offset.bits())
    }

    fn folded(load: &str, constants: &Constants) -> (usize, Vec<String>) {
        let mut func: Function = cranelift_reader::parse_functions(&read_at(load)).expect("the test's CLIF parses").remove(0);
        let count = fold_constant_loads(&mut func, constants);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder())).expect("the folded function passes the verifier");
        let shown = func
            .layout
            .blocks()
            .flat_map(|block| func.layout.block_insts(block))
            .filter_map(|inst| match func.dfg.insts[inst] {
                InstructionData::UnaryGlobalValue { opcode: Opcode::SymbolValue, global_value } => Some(symbol_named(&func, global_value)),
                InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } if imm.bits() != 8 => Some(format!("{:#x}", imm.bits())),
                InstructionData::Load { .. } => Some("load".to_string()),
                _ => None,
            })
            .collect();
        (count, shown)
    }

    #[test]
    fn a_pointer_read_from_read_only_data_is_its_symbol_and_one_read_from_data_not_known_stays_a_load() {
        assert_eq!(
            folded("load.i64 notrap", &holder()),
            (2, vec!["u1:5+0".to_string(), "u1:9+3".to_string(), "u1:5+0".to_string()]),
            "the eight bytes at offset 8 are a pointer to the table, and the two declarations of the holder are one"
        );
        assert_eq!(
            folded("load.i64 notrap", &Constants::default()),
            (0, vec!["u1:5+0".to_string(), "load".to_string(), "u1:5+0".to_string()]),
            "nothing is known about writable data"
        );
    }

    #[test]
    fn bytes_read_from_read_only_data_are_a_constant_and_a_read_straddling_a_pointer_is_not() {
        let mut shifted = holder();
        shifted.get_mut(&TABLE_HOLDER).expect("the holder").pointers[0].offset = 0;
        assert_eq!(
            folded("load.i64 notrap", &shifted),
            (2, vec!["u1:5+0".to_string(), "0x0".to_string(), "u1:5+0".to_string()]),
            "the pointer moved to offset 0 leaves offset 8 plain bytes"
        );
        shifted.get_mut(&TABLE_HOLDER).expect("the holder").pointers[0].offset = 4;
        assert_eq!(
            folded("load.i64 notrap", &shifted),
            (1, vec!["u1:5+0".to_string(), "load".to_string(), "u1:5+0".to_string()]),
            "a pointer at offset 4 covers half the read"
        );
    }

    #[test]
    fn a_byte_read_from_read_only_data_is_extended_by_its_opcode() {
        let mut signed = holder();
        signed.get_mut(&TABLE_HOLDER).expect("the holder").pointers.clear();
        signed.get_mut(&TABLE_HOLDER).expect("the holder").bytes[8] = 0xfe;
        assert_eq!(folded("sload8.i64 notrap", &signed).1[1], "0xfffffffffffffffe", "a sign-extended 0xfe");
        assert_eq!(folded("uload8.i64 notrap", &signed).1[1], "0xfe", "a zero-extended 0xfe");
    }
}
