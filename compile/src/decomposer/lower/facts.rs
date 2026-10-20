use cranelift_codegen::ir::pcc::{Expr, Fact};
use cranelift_codegen::ir::{types, InstructionData, MemFlagsData, MemoryTypeData, MemoryTypeField, Value, ValueDef};

use super::super::arrt::{DATA, LEN};
use super::super::engine::checks_facts;
use super::arrays::is_array;
use super::{Kind, Lower, Version, Width};

const ALLOCATION_SLACK: i64 = 47;

impl Lower<'_, '_> {
    fn states_facts(&self) -> bool {
        checks_facts() && self.width == Width::Narrow
    }

    pub(super) fn owns(&self, name: &str, handle: Value) -> bool {
        let kind = self.kind_of(name);
        let entry = self.fb.func.layout.entry_block();
        self.states_facts()
            && is_array(kind)
            && !matches!(kind, Kind::Tuple(_))
            && self.proved_length(name).is_none()
            && matches!(self.fb.func.dfg.value_def(handle), ValueDef::Param(block, _) if Some(block) == entry)
            && !self.fb.func.memory_types.values().any(|data| matches!(data, MemoryTypeData::Array { root, .. } if *root == handle))
    }

    pub(super) fn own_array(&mut self, name: &str, handle: Value, len: Value) {
        let stride = self.element_bytes(self.kind_of(name));
        let longest = ((i64::MAX - i64::from(DATA) - ALLOCATION_SLACK) / stride) as u64;
        let length_field = MemoryTypeField {
            offset: LEN as u64,
            ty: types::I64,
            fact: Some(Fact::Range { bit_width: 64, min: 0, max: longest }),
            readonly: true,
        };
        self.fb.func.create_memory_type(MemoryTypeData::Array {
            header: DATA as u64,
            stride: stride as u32,
            length: len,
            length_offset: LEN as u64,
            root: handle,
            fields: vec![length_field],
        });
        self.owned.insert(name.to_string());
    }

    fn operand(&self, value: Value) -> Expr {
        match self.fb.func.dfg.value_def(value).inst().map(|inst| &self.fb.func.dfg.insts[inst]) {
            Some(InstructionData::UnaryImm { imm, .. }) => Expr::constant(imm.bits()),
            _ => Expr::value(value, 0),
        }
    }

    fn is_whole_compare(&self, check: Value) -> bool {
        let dfg = &self.fb.func.dfg;
        match dfg.value_def(check).inst().map(|inst| &dfg.insts[inst]) {
            Some(InstructionData::IntCompare { args: [lhs, _], .. }) => dfg.value_type(*lhs) == types::I64,
            _ => false,
        }
    }

    pub(super) fn compares_whole_numbers(&self, checks: &[Value]) -> bool {
        self.states_facts() && checks.iter().all(|&check| self.is_whole_compare(check))
    }

    pub(super) fn enters_nonnegative(&mut self, version: &Version) -> bool {
        if version.entered && !version.arrays.is_empty() {
            return true;
        }
        let Some(&var) = self.vars.get(&version.index) else { return false };
        let entry = self.fb.use_var(var);
        matches!(self.operand(entry), Expr { base: None, offset, .. } if offset >= 0)
    }

    pub(super) fn state_counter(&mut self, counter: Value, bound: Value) {
        let Some(max) = self.operand(bound).offset(-1) else { return };
        self.fb.func.dfg.facts[counter] = Some(Fact::DynamicRange { bit_width: 64, min: Expr::constant(0), max });
    }

    pub(super) fn unstate_unless_relied_on(&mut self, counter: Value) {
        if !self.checked_at.contains(&counter) {
            self.fb.func.dfg.facts[counter] = None;
        }
    }

    pub(super) fn read_flags(&self, at: Value) -> MemFlagsData {
        match self.checked_at.contains(&at) {
            true => MemFlagsData::trusted().with_checked(),
            false => MemFlagsData::trusted(),
        }
    }
}
