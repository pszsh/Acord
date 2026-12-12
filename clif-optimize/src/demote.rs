use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::ir::{Function, Inst, InstBuilder, MemFlagsData, StackSlot, StackSlotData, StackSlotKind, Type, Value, ValueDef, types};

pub(crate) fn demotable(func: &Function, value: Value) -> bool {
    slot_type(func.dfg.value_type(value))
}

pub(crate) fn slot_type(ty: Type) -> bool {
    matches!(ty, types::I8 | types::I16 | types::I32 | types::I64 | types::I128 | types::F32 | types::F64)
}

pub(crate) fn stored(cursor: &mut FuncCursor<'_>, value: Value, slot: StackSlot) {
    let address = cursor.ins().stack_addr(types::I64, slot, 0);
    cursor.ins().store(MemFlagsData::trusted(), value, address, 0);
}

pub(crate) fn demote(func: &mut Function, value: Value, readers: &[Inst]) -> StackSlot {
    let ty = func.dfg.value_type(value);
    let slot = func.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, ty.bytes(), ty.bytes().trailing_zeros() as u8));
    let mut cursor = match func.dfg.value_def(value) {
        ValueDef::Result(inst, _) => FuncCursor::new(func).after_inst(inst),
        ValueDef::Param(block, _) => FuncCursor::new(func).at_first_insertion_point(block),
        other => panic!("a demoted value is a result or a parameter, not {other:?}"),
    };
    stored(&mut cursor, value, slot);
    for &inst in readers {
        let mut cursor = FuncCursor::new(func).at_inst(inst);
        let address = cursor.ins().stack_addr(types::I64, slot, 0);
        let loaded = cursor.ins().load(ty, MemFlagsData::trusted(), address, 0);
        func.dfg.map_inst_values(inst, |read| if read == value { loaded } else { read });
    }
    slot
}
