use std::collections::{BTreeMap, HashMap};

use cranelift_codegen::dominator_tree::DominatorTree;
use cranelift_codegen::entity::{PrimaryMap, SecondaryMap};
use cranelift_codegen::packed_option::PackedOption;
use cranelift_codegen::flowgraph::ControlFlowGraph;
use cranelift_codegen::ir::function::FunctionParameters;
use cranelift_codegen::ir::instructions::InstructionMapper;
use cranelift_codegen::ir::{
    Block, BlockArg, BlockCall, Constant, DataFlowGraph, DynamicStackSlot, ExceptionTable, ExceptionTableData,
    ExceptionTableItem, ExternalName, FuncRef, Function, GlobalValue, GlobalValueData, Immediate, Inst, InstructionData, JumpTable,
    JumpTableData, SigRef, SourceLoc, StackSlot, Value, ValueLabelAssignments, ValueList,
};

#[derive(Default)]
struct Seen {
    funcs: Vec<FuncRef>,
    globals: Vec<GlobalValue>,
}

struct Renamed<'a> {
    funcs: &'a HashMap<FuncRef, FuncRef>,
    globals: &'a HashMap<GlobalValue, GlobalValue>,
}

macro_rules! unchanged {
    () => {
        fn map_value(&mut self, value: Value) -> Value {
            value
        }
        fn map_value_list(&mut self, value_list: ValueList) -> ValueList {
            value_list
        }
        fn map_jump_table(&mut self, jump_table: JumpTable) -> JumpTable {
            jump_table
        }
        fn map_exception_table(&mut self, exception_table: ExceptionTable) -> ExceptionTable {
            exception_table
        }
        fn map_block_call(&mut self, block_call: BlockCall) -> BlockCall {
            block_call
        }
        fn map_block(&mut self, block: Block) -> Block {
            block
        }
        fn map_sig_ref(&mut self, sig_ref: SigRef) -> SigRef {
            sig_ref
        }
        fn map_stack_slot(&mut self, stack_slot: StackSlot) -> StackSlot {
            stack_slot
        }
        fn map_dynamic_stack_slot(&mut self, dynamic_stack_slot: DynamicStackSlot) -> DynamicStackSlot {
            dynamic_stack_slot
        }
        fn map_constant(&mut self, constant: Constant) -> Constant {
            constant
        }
        fn map_immediate(&mut self, immediate: Immediate) -> Immediate {
            immediate
        }
    };
}

impl InstructionMapper for Seen {
    unchanged!();

    fn map_func_ref(&mut self, func_ref: FuncRef) -> FuncRef {
        self.funcs.push(func_ref);
        func_ref
    }

    fn map_global_value(&mut self, global_value: GlobalValue) -> GlobalValue {
        self.globals.push(global_value);
        global_value
    }
}

impl InstructionMapper for Renamed<'_> {
    unchanged!();

    fn map_func_ref(&mut self, func_ref: FuncRef) -> FuncRef {
        self.funcs[&func_ref]
    }

    fn map_global_value(&mut self, global_value: GlobalValue) -> GlobalValue {
        self.globals[&global_value]
    }
}

struct Renumbered<'a> {
    from: &'a DataFlowGraph,
    values: &'a SecondaryMap<Value, PackedOption<Value>>,
    blocks: &'a SecondaryMap<Block, PackedOption<Block>>,
    into: &'a mut DataFlowGraph,
}

impl Renumbered<'_> {
    fn value(&self, value: Value) -> Value {
        self.values[self.from.resolve_aliases(value)].expect("a value a kept instruction reads is defined in a kept block")
    }

    fn block(&self, block: Block) -> Block {
        self.blocks[block].expect("a block a kept instruction branches to is in the layout")
    }
}

impl InstructionMapper for Renumbered<'_> {
    fn map_value(&mut self, value: Value) -> Value {
        self.value(value)
    }

    fn map_value_list(&mut self, list: ValueList) -> ValueList {
        let mut kept = ValueList::new();
        for &value in list.as_slice(&self.from.value_lists) {
            let value = self.value(value);
            kept.push(value, &mut self.into.value_lists);
        }
        kept
    }

    fn map_global_value(&mut self, global_value: GlobalValue) -> GlobalValue {
        global_value
    }

    fn map_jump_table(&mut self, jump_table: JumpTable) -> JumpTable {
        let table = &self.from.jump_tables[jump_table];
        let default = self.map_block_call(table.default_block());
        let entries: Vec<BlockCall> = table.as_slice().iter().map(|&call| self.map_block_call(call)).collect();
        self.into.jump_tables.push(JumpTableData::new(default, &entries))
    }

    fn map_exception_table(&mut self, exception_table: ExceptionTable) -> ExceptionTable {
        let table = &self.from.exception_tables[exception_table];
        let normal_return = self.map_block_call(*table.normal_return());
        let items: Vec<ExceptionTableItem> = table
            .items()
            .map(|item| match item {
                ExceptionTableItem::Tag(tag, call) => ExceptionTableItem::Tag(tag, self.map_block_call(call)),
                ExceptionTableItem::Default(call) => ExceptionTableItem::Default(self.map_block_call(call)),
                ExceptionTableItem::Context(value) => ExceptionTableItem::Context(self.value(value)),
            })
            .collect();
        self.into.exception_tables.push(ExceptionTableData::new(table.signature(), normal_return, items))
    }

    fn map_block_call(&mut self, call: BlockCall) -> BlockCall {
        let block = self.block(call.block(&self.from.value_lists));
        let args: Vec<BlockArg> = call
            .args(&self.from.value_lists)
            .map(|arg| match arg {
                BlockArg::Value(value) => BlockArg::Value(self.value(value)),
                other => other,
            })
            .collect();
        BlockCall::new(block, args, &mut self.into.value_lists)
    }

    fn map_block(&mut self, block: Block) -> Block {
        self.block(block)
    }

    fn map_func_ref(&mut self, func_ref: FuncRef) -> FuncRef {
        func_ref
    }

    fn map_sig_ref(&mut self, sig_ref: SigRef) -> SigRef {
        sig_ref
    }

    fn map_stack_slot(&mut self, stack_slot: StackSlot) -> StackSlot {
        stack_slot
    }

    fn map_dynamic_stack_slot(&mut self, dynamic_stack_slot: DynamicStackSlot) -> DynamicStackSlot {
        dynamic_stack_slot
    }

    fn map_constant(&mut self, constant: Constant) -> Constant {
        constant
    }

    fn map_immediate(&mut self, immediate: Immediate) -> Immediate {
        immediate
    }
}

fn emptied(func: &Function) -> Function {
    let mut kept = Function::with_name_signature(func.name.clone(), func.signature.clone());
    kept.params = func.params.clone();
    kept.sized_stack_slots = func.sized_stack_slots.clone();
    kept.dynamic_stack_slots = func.dynamic_stack_slots.clone();
    kept.global_values = func.global_values.clone();
    kept.global_value_facts = func.global_value_facts.clone();
    kept.memory_types = func.memory_types.clone();
    kept.stack_limit = func.stack_limit;
    let dfg = &mut kept.dfg;
    dfg.dynamic_types = func.dfg.dynamic_types.clone();
    dfg.signatures = func.dfg.signatures.clone();
    dfg.ext_funcs = func.dfg.ext_funcs.clone();
    dfg.constants = func.dfg.constants.clone();
    dfg.immediates = func.dfg.immediates.clone();
    dfg.mem_flags = func.dfg.mem_flags.clone();
    dfg.alias_regions = func.dfg.alias_regions.clone();
    kept
}

/// rebuilds the function from only the blocks and instructions its layout reaches
pub(crate) fn compacted(func: &Function) -> Function {
    let mut kept = emptied(func);
    let mut values: SecondaryMap<Value, PackedOption<Value>> = SecondaryMap::with_capacity(func.dfg.num_values());
    let mut blocks: SecondaryMap<Block, PackedOption<Block>> = SecondaryMap::with_capacity(func.dfg.num_blocks());
    let cfg = ControlFlowGraph::with_function(func);
    let domtree = DominatorTree::with_function(func, &cfg);
    for block in func.layout.blocks().filter(|&block| domtree.is_reachable(block)) {
        let new_block = kept.dfg.make_block();
        blocks[block] = new_block.into();
        for &param in func.dfg.block_params(block) {
            let new_param = kept.dfg.append_block_param(new_block, func.dfg.value_type(param));
            kept.dfg.facts[new_param] = func.dfg.facts[param].clone();
            values[param] = new_param.into();
        }
        kept.layout.append_block(new_block);
        if func.layout.is_cold(block) {
            kept.layout.set_cold(new_block);
        }
    }
    for &block in domtree.cfg_rpo() {
        let new_block = blocks[block].expect("every reached block was made");
        for inst in func.layout.block_insts(block) {
            let mut renumbered = Renumbered { from: &func.dfg, values: &values, blocks: &blocks, into: &mut kept.dfg };
            let data = func.dfg.insts[inst].map(&mut renumbered);
            let new_inst = kept.dfg.make_inst(data);
            kept.dfg.make_inst_results(new_inst, func.dfg.ctrl_typevar(inst));
            let results = func.dfg.inst_results(inst);
            assert_eq!(results.len(), kept.dfg.inst_results(new_inst).len(), "a compacted instruction has as many results as before");
            for (num, &result) in results.iter().enumerate() {
                let new_result = kept.dfg.inst_results(new_inst)[num];
                assert_eq!(func.dfg.value_type(result), kept.dfg.value_type(new_result), "a compacted result keeps its type");
                kept.dfg.facts[new_result] = func.dfg.facts[result].clone();
                values[result] = new_result.into();
            }
            kept.layout.append_inst(new_inst, new_block);
            let srcloc = func.srclocs[inst];
            if !srcloc.is_default() {
                kept.srclocs[new_inst] = srcloc;
            }
            let tags = func.debug_tags.get(inst);
            if !tags.is_empty() {
                kept.debug_tags.set(new_inst, tags.iter().cloned());
            }
            for entry in func.dfg.user_stack_map_entries(inst).unwrap_or_default() {
                kept.dfg.append_user_stack_map_entry(new_inst, entry.clone());
            }
        }
    }
    kept.dfg.values_labels = func.dfg.values_labels.as_ref().map(|labels| kept_labels(labels, &func.dfg, &values));
    kept
}

fn kept_labels(labels: &BTreeMap<Value, ValueLabelAssignments>, dfg: &DataFlowGraph, values: &SecondaryMap<Value, PackedOption<Value>>) -> BTreeMap<Value, ValueLabelAssignments> {
    labels
        .iter()
        .filter_map(|(&value, assignment)| {
            let kept = values[value].expand()?;
            let assignment = match assignment {
                ValueLabelAssignments::Starts(starts) => ValueLabelAssignments::Starts(starts.clone()),
                ValueLabelAssignments::Alias { from, value } => ValueLabelAssignments::Alias { from: *from, value: values[dfg.resolve_aliases(*value)].expand()? },
            };
            Some((kept, assignment))
        })
        .collect()
}

fn base_of(data: &GlobalValueData) -> Option<GlobalValue> {
    match *data {
        GlobalValueData::Load { base, .. } | GlobalValueData::IAddImm { base, .. } => Some(base),
        _ => None,
    }
}

fn with_base(data: &GlobalValueData, globals: &HashMap<GlobalValue, GlobalValue>) -> GlobalValueData {
    match data.clone() {
        GlobalValueData::Load { base, offset, global_type, flags } => GlobalValueData::Load { base: globals[&base], offset, global_type, flags },
        GlobalValueData::IAddImm { base, offset, global_type } => GlobalValueData::IAddImm { base: globals[&base], offset, global_type },
        other => other,
    }
}

fn renamed(name: &ExternalName, from: &FunctionParameters, into: &mut FunctionParameters) -> ExternalName {
    match name {
        ExternalName::User(at) => ExternalName::User(into.ensure_user_func_name(from.user_named_funcs()[*at].clone())),
        other => other.clone(),
    }
}

pub(crate) fn without_dead_names(original: &Function) -> Function {
    let compact = compacted(original);
    let func = &compact;
    assert!(func.dynamic_stack_slots.is_empty() && func.dfg.dynamic_types.is_empty(), "a function the optimizer keeps has no dynamic vector types, which could name a global value");
    let insts: Vec<Inst> = func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).collect();
    let mut seen = Seen::default();
    for &inst in &insts {
        func.dfg.insts[inst].map(&mut seen);
    }
    seen.globals.extend(func.stack_limit);
    let mut next = 0;
    while let Some(&global) = seen.globals.get(next) {
        next += 1;
        seen.globals.extend(base_of(&func.global_values[global]));
    }
    seen.funcs.sort_unstable();
    seen.funcs.dedup();
    seen.globals.sort_unstable();
    seen.globals.dedup();

    let mut params = FunctionParameters::new();
    if func.params.base_srcloc() != SourceLoc::default() {
        params.ensure_base_srcloc(func.params.base_srcloc());
    }
    let mut ext_funcs = PrimaryMap::new();
    let funcs: HashMap<FuncRef, FuncRef> = seen
        .funcs
        .iter()
        .map(|&old| {
            let mut data = func.dfg.ext_funcs[old].clone();
            data.name = renamed(&data.name, &func.params, &mut params);
            (old, ext_funcs.push(data))
        })
        .collect();
    let globals: HashMap<GlobalValue, GlobalValue> = seen.globals.iter().enumerate().map(|(at, &old)| (old, GlobalValue::from_u32(at as u32))).collect();
    let mut global_values = PrimaryMap::new();
    for &old in &seen.globals {
        let mut data = with_base(&func.global_values[old], &globals);
        if let GlobalValueData::Symbol { name, .. } = &mut data {
            *name = renamed(name, &func.params, &mut params);
        }
        global_values.push(data);
    }

    let mut global_value_facts = SecondaryMap::new();
    for (&old, &new) in &globals {
        global_value_facts[new] = func.global_value_facts[old].clone();
    }
    let stack_limit = func.stack_limit.map(|limit| globals[&limit]);
    let mut renaming = Renamed { funcs: &funcs, globals: &globals };
    let renamed: Vec<(Inst, InstructionData)> = insts.into_iter().map(|inst| (inst, func.dfg.insts[inst].map(&mut renaming))).collect();

    let mut kept = compact;
    kept.params = params;
    kept.dfg.ext_funcs = ext_funcs;
    kept.global_values = global_values;
    kept.global_value_facts = global_value_facts;
    kept.stack_limit = stack_limit;
    for (inst, data) in renamed {
        kept.dfg.insts[inst] = data;
    }
    kept
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::ir::pcc::Fact;
    use cranelift_codegen::ir::{GlobalValue, MemoryType, Value, ValueLabelAssignments};

    use super::without_dead_names;

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        match got == wanted {
            true => Ok(()),
            false => Err(format!("{what}: got {got:?}, wanted {wanted:?}")),
        }
    }

    const TWO_SYMBOLS: &str = "
function u0:0() -> i64 {
    gv0 = symbol colocated u1:7
    gv1 = symbol colocated u1:8

block0:
    v0 = symbol_value.i64 gv1
    return v0
}
";

    fn fact_after_stripping(on: u32) -> Option<Fact> {
        let mut func = cranelift_reader::parse_functions(TWO_SYMBOLS).expect("the test's CLIF parses").remove(0);
        let fact = Fact::Mem { ty: MemoryType::from_u32(0), min_offset: 0, max_offset: 0, nullable: false };
        func.global_value_facts[GlobalValue::from_u32(on)] = Some(fact);
        without_dead_names(&func).global_value_facts[GlobalValue::from_u32(0)].clone()
    }

    #[test]
    fn a_global_value_kept_keeps_its_fact_under_its_new_number_and_one_dropped_takes_its_fact_with_it() {
        let fact = Fact::Mem { ty: MemoryType::from_u32(0), min_offset: 0, max_offset: 0, nullable: false };
        is(fact_after_stripping(1), Some(fact), "the fact on the symbol the code reads, which becomes gv0").expect("the fact moves with its global value");
        is(fact_after_stripping(0), None, "the fact on the symbol nothing reads").expect("the dropped global value's fact is not left on the one that takes its number");
    }

    const USED_BEFORE_DEFINED: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    jump block1

block2:
    v3 = iadd.i64 v1, v2
    return v3

block1:
    v1 = iconst.i64 7
    v2 = iadd v0, v1
    v4 = imul v0, v0
    jump block2
}
";

    fn parsed_with(dropping_the_dead_multiply: bool) -> cranelift_codegen::ir::Function {
        let mut func = cranelift_reader::parse_functions(USED_BEFORE_DEFINED).expect("the test's CLIF parses").remove(0);
        if dropping_the_dead_multiply {
            let multiply = func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).find(|&inst| func.dfg.insts[inst].opcode() == cranelift_codegen::ir::Opcode::Imul).expect("the function multiplies");
            func.layout.remove_inst(multiply);
        }
        func
    }

    fn compacted_with(dropping_the_dead_multiply: bool) -> (usize, String) {
        let kept = super::compacted(&parsed_with(dropping_the_dead_multiply));
        (kept.dfg.num_insts(), kept.display().to_string())
    }

    fn labelled_after_compacting(dropping_the_dead_multiply: bool) -> Vec<(u32, u32)> {
        use cranelift_codegen::ir::ValueLabel;
        let mut func = parsed_with(dropping_the_dead_multiply);
        func.dfg.collect_debug_info();
        for (value, label) in [(2, 20), (4, 40)] {
            let start = cranelift_codegen::ir::ValueLabelStart { from: cranelift_codegen::ir::RelSourceLoc::default(), label: ValueLabel::from_u32(label) };
            func.dfg.values_labels.as_mut().expect("debug info is collected").insert(Value::from_u32(value), ValueLabelAssignments::Starts(vec![start]));
        }
        let mut kept = super::compacted(&func);
        kept.dfg
            .values_labels
            .take()
            .expect("labels collected stay collected")
            .into_iter()
            .map(|(value, assignment)| match assignment {
                ValueLabelAssignments::Starts(starts) => (value.as_u32(), starts[0].label.as_u32()),
                ValueLabelAssignments::Alias { .. } => panic!("the test labels with starts"),
            })
            .collect()
    }

    #[test]
    fn a_label_stays_on_its_value_under_the_new_number_and_leaves_with_a_dropped_value() {
        is(labelled_after_compacting(true), vec![(2, 20)], "labels after the multiply leaves the layout").expect("v2 keeps its number and its label, and the multiply's label is gone");
        is(is(labelled_after_compacting(false), vec![(2, 20)], "labels with the multiply laid out"), Err("labels with the multiply laid out: got [(2, 20), (3, 40)], wanted [(2, 20)]".to_string()), "labels with the multiply kept")
            .expect("a laid-out value keeps its label");
    }

    const COMPACTED: &str = "function u0:0(i64) -> i64 fast {
block0(v0: i64):
    jump block2

block1:
    v3 = iadd.i64 v1, v2
    return v3

block2:
    v1 = iconst.i64 7
    v2 = iadd v0, v1
    jump block1
}
";

    #[test]
    fn a_compacted_function_holds_only_the_instructions_its_layout_reaches_even_when_a_use_comes_before_its_definition() {
        let (insts, text) = compacted_with(true);
        is(insts, 6, "instructions held after the multiply leaves the layout").expect("the multiply's slot is gone");
        let wanted = cranelift_reader::parse_functions(COMPACTED).expect("the expected CLIF parses").remove(0).display().to_string();
        is(text, wanted, "the compacted function").expect("the same code in the same block order, numbered afresh");
        is(is(compacted_with(false).0, 6, "instructions held with the multiply still laid out"), Err("instructions held with the multiply still laid out: got 7, wanted 6".to_string()), "the count with the multiply kept")
            .expect("a laid-out instruction is kept");
    }
}
