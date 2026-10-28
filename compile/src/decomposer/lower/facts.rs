use cranelift_codegen::ir::pcc::{ArrayLayout, Counted, Elements, Expr, Fact};
use cranelift_codegen::ir::{types, GlobalValue, InstBuilder, MemFlagsData, MemoryType, MemoryTypeData, MemoryTypeField, Value};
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
    let longest = ((i64::MAX - i64::from(DATA) - ALLOCATION_SLACK) / i64::from(stride)) as u64;
    ArrayLayout { header: DATA as u64, stride, length_offset: LEN as u64, capacity_offset: Some(CAP as u64), longest, shortest: 0, elements }
}

pub fn exactly(contract: Fact, length: u64) -> Fact {
    match contract {
        Fact::ArrayPointer { mut layout, offset, nullable, counted } => {
            layout.longest = length;
            layout.shortest = length;
            Fact::ArrayPointer { layout, offset, nullable, counted }
        }
        other => other,
    }
}

pub fn contract_of_stride(stride: u32) -> Fact {
    Fact::ArrayPointer { layout: layout_holding(stride, Elements::Values), offset: 0, nullable: false, counted: None }
}

pub fn counted_by(contract: Fact, count: Count) -> Fact {
    let counted = match count {
        Count::Argument(argument) => Counted::Argument(argument),
        Count::ArrayAt(argument) => Counted::ArrayAt(argument),
        Count::Grown(argument) => Counted::Grown(argument),
    };
    match contract {
        Fact::ArrayPointer { layout, offset, nullable, .. } => Fact::ArrayPointer { layout, offset, nullable, counted: Some(counted) },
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
    let elements = match layouts.element(kind) {
        Some(element) if element == kind => Elements::Itself,
        Some(element) if is_buffer(element) && !matches!(kind, Kind::Tuple(_)) => Elements::Arrays(Box::new(layout_of(element, layouts))),
        _ => Elements::Values,
    };
    layout_holding(stride_of(kind), elements)
}

pub fn contract(kind: Kind, layouts: &LayoutRegistry) -> Option<Fact> {
    is_array(kind).then(|| Fact::ArrayPointer { layout: layout_of(kind, layouts), offset: 0, nullable: false, counted: None })
}

pub fn holds_arrays(contract: &Fact) -> bool {
    !matches!(contract, Fact::ArrayPointer { layout: ArrayLayout { elements: Elements::Values, .. }, .. })
}

pub fn cell_of(contract: Fact) -> MemoryTypeData {
    let handle = MemoryTypeField { offset: 0, ty: types::I64, fact: Some(contract), readonly: true };
    MemoryTypeData::Struct { size: 8, fields: vec![handle] }
}

pub fn proved_range(kind: Kind, given: Option<&Interval>) -> Option<Fact> {
    let (least, most) = given?.least.zip(given?.most)?;
    (kind == Kind::Int).then(|| Fact::DynamicRange { bit_width: 64, min: Expr::constant(least), max: Expr::constant(most) })
}

pub fn buffer_of(kinds: &[Kind], slot: i32, layouts: &LayoutRegistry, given: &[Interval]) -> Option<MemoryTypeData> {
    let fields: Vec<MemoryTypeField> = kinds
        .iter()
        .enumerate()
        .filter_map(|(i, &kind)| {
            contract(kind, layouts)
                .or_else(|| proved_range(kind, given.get(i)))
                .map(|fact| MemoryTypeField { offset: (i as i64 * i64::from(slot)) as u64, ty: types::I64, fact: Some(fact), readonly: true })
        })
        .collect();
    (!fields.is_empty()).then(|| MemoryTypeData::Struct { size: (kinds.len() as i64 * i64::from(slot)) as u64, fields })
}

pub fn buffer_fact(kinds: &[Kind], slot: i32, layouts: &LayoutRegistry, given: &[Interval]) -> Option<Fact> {
    buffer_of(kinds, slot, layouts, given).map(|_| Fact::Mem { ty: MemoryType::from_u32(0), min_offset: 0, max_offset: 0, nullable: false })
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
