use cranelift_codegen::ir::pcc::{ArrayLayout, Counted, Elements, Expr, Fact};
use cranelift_codegen::ir::{types, AbiParam, Function, GlobalValue, InstBuilder, MemFlagsData, MemoryType, MemoryTypeData, MemoryTypeField, Type, Value};
use cranelift_frontend::FunctionBuilder;
use cranelift_jit::JITModule;

use super::super::arrt::{empty_header, Count, CAP, DATA, LEN};
use super::super::imports::constant_cell;
use super::super::interval::Interval;
use super::super::resolve::LayoutRegistry;
use super::arrays::{is_array, is_buffer, stored_in};
use super::{Kind, Lower};

const ALLOCATION_SLACK: i64 = 47;

fn layout_holding(stride: u32, elements: Elements) -> ArrayLayout {
    let longest = (((i64::MAX - i64::from(DATA) - ALLOCATION_SLACK) / i64::from(stride)) as u64).min(super::super::arrt::LONGEST as u64);
    ArrayLayout { header: DATA as u64, stride, length_offset: LEN as u64, capacity_offset: Some(CAP as u64), longest, shortest: 0, elements }
}

pub fn exactly(contract: Fact, length: u64) -> Fact {
    match contract {
        Fact::ArrayPointer { mut layout, offset, nullable, lent, counted } => {
            layout.longest = length;
            layout.shortest = length;
            Fact::ArrayPointer { layout, offset, nullable, lent, counted }
        }
        other => other,
    }
}

pub fn contract_of_stride(stride: u32) -> Fact {
    Fact::ArrayPointer { layout: layout_holding(stride, Elements::Values), offset: 0, nullable: false, lent: false, counted: None }
}

pub fn counted_by(contract: Fact, count: Count) -> Fact {
    let counted = match count {
        Count::Argument(argument) => Counted::Argument(argument),
        Count::ArrayAt(argument) => Counted::ArrayAt(argument),
        Count::Grown(argument) => Counted::Grown(argument),
    };
    match contract {
        Fact::ArrayPointer { layout, offset, nullable, lent, .. } => Fact::ArrayPointer { layout, offset, nullable, lent, counted: Some(counted) },
        other => other,
    }
}

pub fn stride_of(kind: Kind) -> u32 {
    match kind {
        Kind::Str => 1,
        other => stored_in(other).bytes() as u32,
    }
}

pub fn layout_of(kind: Kind, layouts: &LayoutRegistry) -> ArrayLayout {
    match kind {
        Kind::Str => layout_holding(stride_of(kind), Elements::Text),
        Kind::Tuple(id) => tuple_layout(layouts.tuple_kinds(id), layouts),
        _ => {
            let elements = match layouts.element(kind) {
                Some(element) if element == kind => Elements::Itself,
                Some(element) if is_buffer(element) => Elements::Arrays(Box::new(layout_of(element, layouts))),
                _ => Elements::Values,
            };
            layout_holding(stride_of(kind), elements)
        }
    }
}

fn tuple_layout(slots: &[Kind], layouts: &LayoutRegistry) -> ArrayLayout {
    let held = slots.iter().map(|&slot| is_buffer(slot).then(|| layout_of(slot, layouts))).collect();
    let count = slots.len() as u64;
    ArrayLayout { longest: count, shortest: count, ..layout_holding(8, Elements::Tuple(held)) }
}

pub fn contract(kind: Kind, layouts: &LayoutRegistry) -> Option<Fact> {
    is_array(kind).then(|| Fact::ArrayPointer { layout: layout_of(kind, layouts), offset: 0, nullable: false, lent: false, counted: None })
}

pub fn passed(kind: Kind, layouts: &LayoutRegistry) -> Option<Fact> {
    match kind {
        Kind::Str => Some(Fact::ArrayPointer { layout: layout_of(Kind::Str, layouts), offset: 0, nullable: false, lent: false, counted: None }),
        other => contract(other, layouts),
    }
}

pub fn lent(contract: Fact) -> Fact {
    match contract {
        Fact::ArrayPointer { layout, offset, nullable, counted, .. } => Fact::ArrayPointer { layout, offset, nullable, lent: true, counted },
        other => other,
    }
}

pub fn holds_arrays(contract: &Fact) -> bool {
    matches!(contract, Fact::ArrayPointer { layout: ArrayLayout { elements: Elements::Itself | Elements::Arrays(_), .. }, .. })
}

pub fn out_of(contract: Fact) -> MemoryTypeData {
    let handle = MemoryTypeField { offset: 0, ty: types::I64, fact: Some(contract), readonly: false };
    MemoryTypeData::Struct { size: 16, fields: vec![handle] }
}

pub fn cell_of(contract: Fact) -> MemoryTypeData {
    let handle = MemoryTypeField { offset: 0, ty: types::I64, fact: Some(contract), readonly: true };
    MemoryTypeData::Struct { size: 8, fields: vec![handle] }
}

pub fn proved_range(kind: Kind, given: Option<&Interval>) -> Option<Fact> {
    let (least, most) = given?.least.zip(given?.most)?;
    (kind == Kind::Int).then(|| Fact::DynamicRange { bit_width: 64, min: Expr::constant(least), max: Expr::constant(most) })
}

pub fn state_type() -> MemoryType {
    MemoryType::from_u32(0)
}

pub fn spill_type() -> MemoryType {
    MemoryType::from_u32(1)
}

pub fn buffer_type() -> MemoryType {
    MemoryType::from_u32(2)
}

pub fn standard_types(func: &mut Function) {
    assert!(func.memory_types.is_empty(), "the call state and the spill buffer are a function's first memory types");
    func.create_memory_type(call_state());
    func.create_memory_type(MemoryTypeData::Memory { size: 0 });
}

fn call_state() -> MemoryTypeData {
    use super::super::callrt::{CALLED_CRATE_OFFSET, DEPTH_OFFSET, PAST_EXACT_OFFSET, PENDING_OFFSET, SIGNED_ZERO_OFFSET, SPILL_OFFSET, STATUS_OFFSET};
    let word = |offset: i32, readonly: bool, fact: Option<Fact>| MemoryTypeField { offset: offset as u64, ty: types::I64, fact, readonly };
    let spill = Fact::Mem { ty: spill_type(), min_offset: 0, max_offset: 0, nullable: false };
    MemoryTypeData::Struct {
        size: 72,
        fields: vec![
            word(STATUS_OFFSET, false, None),
            word(DEPTH_OFFSET, false, None),
            word(16, true, None),
            word(24, true, None),
            word(SPILL_OFFSET, true, Some(spill)),
            word(PENDING_OFFSET, false, None),
            word(PAST_EXACT_OFFSET, false, None),
            word(SIGNED_ZERO_OFFSET, true, None),
            word(CALLED_CRATE_OFFSET, false, None),
        ],
    }
}

pub fn state_param(pointer: Type) -> AbiParam {
    AbiParam::new(pointer).with_fact(Fact::Mem { ty: state_type(), min_offset: 0, max_offset: 0, nullable: false })
}

pub fn spilled(func: &mut Function, bytes: u64) {
    let held = match func.memory_types[spill_type()] {
        MemoryTypeData::Memory { size } => size,
        _ => 0,
    };
    func.memory_types[spill_type()] = MemoryTypeData::Memory { size: held.max(bytes) };
}

pub fn buffer_of(kinds: &[Kind], slot: i32, layouts: &LayoutRegistry, given: &[Interval], ty: impl Fn(Kind) -> Type, result: Option<Type>) -> MemoryTypeData {
    let mut fields: Vec<MemoryTypeField> = kinds
        .iter()
        .enumerate()
        .map(|(i, &kind)| MemoryTypeField {
            offset: (i as i64 * i64::from(slot)) as u64,
            ty: ty(kind),
            fact: passed(kind, layouts).or_else(|| proved_range(kind, given.get(i))),
            readonly: true,
        })
        .collect();
    let mut size = kinds.len() as i64 * i64::from(slot);
    if let Some(result) = result {
        fields.push(MemoryTypeField { offset: size as u64, ty: result, fact: None, readonly: false });
        size += i64::from(slot);
    }
    MemoryTypeData::Struct { size: size as u64, fields }
}

pub fn buffer_fact() -> Fact {
    Fact::Mem { ty: buffer_type(), min_offset: 0, max_offset: 0, nullable: false }
}

pub fn cell_load(fb: &mut FunctionBuilder, gv: GlobalValue, ty: MemoryType) -> Value {
    fb.func.global_value_facts[gv] = Some(Fact::Mem { ty, min_offset: 0, max_offset: 0, nullable: false });
    let cell = fb.ins().symbol_value(types::I64, gv);
    fb.ins().load(types::I64, MemFlagsData::trusted().with_readonly().with_can_move().with_checked(), cell, 0)
}

pub fn shared_empty(module: &mut JITModule, fb: &mut FunctionBuilder, contract: Fact) -> Result<Value, String> {
    let gv = constant_cell(module, fb.func, empty_header())?;
    let ty = fb.func.create_memory_type(cell_of(contract));
    Ok(cell_load(fb, gv, ty))
}

pub fn slot_flags(kind: Kind, proved: bool) -> MemFlagsData {
    match is_array(kind) || proved {
        true => MemFlagsData::trusted().with_checked(),
        false => MemFlagsData::trusted(),
    }
}

impl Lower<'_, '_> {
    pub(super) fn contract(&self, kind: Kind) -> Option<Fact> {
        contract(kind, &self.layouts.borrow())
    }

    pub(super) fn constant_cell_type(&mut self, contract: &Fact) -> MemoryType {
        if let Some(&ty) = self.cells.get(contract) {
            return ty;
        }
        let ty = self.fb.func.create_memory_type(cell_of(contract.clone()));
        self.cells.insert(contract.clone(), ty);
        ty
    }

    pub(super) fn out_type(&mut self, contract: &Fact) -> MemoryType {
        if let Some(&ty) = self.outs.get(contract) {
            return ty;
        }
        let ty = self.fb.func.create_memory_type(out_of(contract.clone()));
        self.outs.insert(contract.clone(), ty);
        ty
    }

    pub(super) fn cell_handle(&mut self, handle: i64, contract: Fact) -> Result<Value, String> {
        let gv = self.imports.constant(self.fb.func, handle)?;
        let ty = self.constant_cell_type(&contract);
        Ok(cell_load(&mut self.fb, gv, ty))
    }

    pub(super) fn nothing_of(&mut self, kind: Kind) -> Result<Value, String> {
        match self.contract(kind) {
            Some(contract) => self.cell_handle(empty_header(), exactly(contract, 0)),
            None => Ok(self.zero_of(kind)),
        }
    }

    pub(super) fn access_flags(&self, at: Value) -> MemFlagsData {
        match self.checked_at.contains(&at) {
            true => MemFlagsData::trusted().with_checked(),
            false => MemFlagsData::trusted(),
        }
    }
}
