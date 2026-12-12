use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{
    Block, BlockArg, BlockCall, Function, Inst, InstBuilder, InstructionData, Opcode, Value, ValueDef,
};

use crate::forward::address_of;

const BUDGET: usize = 6;
const FEWEST_VALUES: usize = 3;

#[derive(Clone, Copy)]
enum Node {
    Value(Value),
    Branch(Value, usize, usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Distinct {
    Constant(i64),
    Named(Value),
}

enum Made {
    Selects,
    Absolute(Value),
}

struct Tree {
    root: Block,
    join: Block,
    nodes: Vec<Node>,
    top: usize,
    made: Made,
    hoisted: Vec<Inst>,
    removed: Vec<Block>,
}

struct Walk<'a> {
    func: &'a Function,
    join: Option<Block>,
    nodes: Vec<Node>,
    seen: HashMap<Block, Option<usize>>,
    hoisted: Vec<Inst>,
    blocks: Vec<Block>,
    passing: Vec<Block>,
    spent: usize,
}

pub(crate) fn select_choices(func: &mut Function) -> usize {
    let entries = entries(func);
    let mut taken: HashSet<Block> = HashSet::default();
    let mut trees = Vec::new();
    for root in func.layout.blocks() {
        if taken.contains(&root) {
            continue;
        }
        let Some(tree) = tree(func, &entries, root) else { continue };
        if std::iter::once(&root).chain(&tree.removed).any(|block| taken.contains(block)) {
            continue;
        }
        taken.insert(root);
        taken.extend(tree.removed.iter().copied());
        trees.push(tree);
    }
    for tree in &trees {
        apply(func, tree);
    }
    trees.len()
}

fn entries(func: &Function) -> HashMap<Block, Vec<Block>> {
    let mut entries: HashMap<Block, Vec<Block>> = HashMap::default();
    for block in func.layout.blocks() {
        let Some(last) = func.layout.last_inst(block) else { continue };
        let pool = &func.dfg.value_lists;
        for call in func.dfg.insts[last].branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables) {
            entries.entry(call.block(pool)).or_default().push(block);
        }
    }
    entries
}

fn cheap(func: &Function, inst: Inst) -> bool {
    let opcode = func.dfg.insts[inst].opcode();
    !(opcode.can_load()
        || opcode.can_store()
        || opcode.can_trap()
        || opcode.is_call()
        || opcode.is_branch()
        || opcode.is_terminator()
        || opcode.other_side_effects())
}

fn constant(func: &Function, value: Value) -> Option<i64> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(func.dfg.resolve_aliases(value)) else { return None };
    match func.dfg.insts[inst] {
        InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
        _ => None,
    }
}

fn is_constant(func: &Function, inst: Inst) -> bool {
    matches!(func.dfg.insts[inst], InstructionData::UnaryImm { opcode: Opcode::Iconst, .. })
}

fn forwards(func: &Function, block: Block) -> Option<BlockCall> {
    let params = func.dfg.block_params(block);
    let first = func.layout.first_inst(block)?;
    let InstructionData::Jump { destination, .. } = func.dfg.insts[first] else { return None };
    let pool = &func.dfg.value_lists;
    let passed: Vec<BlockArg> = destination.args(pool).collect();
    let own: Vec<BlockArg> = params.iter().map(|&param| BlockArg::Value(param)).collect();
    (passed == own).then_some(destination)
}

impl Walk<'_> {
    fn push(&mut self, node: Node) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    fn passed_on(&mut self, mut block: Block) -> Block {
        let mut steps: Vec<Block> = Vec::new();
        while !steps.contains(&block)
            && let Some(onward) = forwards(self.func, block)
        {
            steps.push(block);
            block = onward.block(&self.func.dfg.value_lists);
        }
        for step in steps {
            if !self.passing.contains(&step) {
                self.passing.push(step);
            }
        }
        block
    }

    fn edge(&mut self, call: BlockCall) -> Option<usize> {
        let pool = &self.func.dfg.value_lists;
        let args: Vec<BlockArg> = call.args(pool).collect();
        let block = self.passed_on(call.block(pool));
        match args[..] {
            [] => self.node(block),
            [BlockArg::Value(value)] => {
                let params = self.func.dfg.block_params(block).len();
                (*self.join.get_or_insert(block) == block && params == 1).then(|| self.push(Node::Value(value)))
            }
            _ => None,
        }
    }

    fn node(&mut self, block: Block) -> Option<usize> {
        if let Some(&made) = self.seen.get(&block) {
            return made;
        }
        if !self.func.dfg.block_params(block).is_empty()
            || self.func.layout.is_cold(block)
            || Some(block) == self.func.layout.entry_block()
        {
            return None;
        }
        self.seen.insert(block, None);
        self.blocks.push(block);
        let last = self.func.layout.last_inst(block)?;
        for inst in self.func.layout.block_insts(block).filter(|&inst| inst != last) {
            if !cheap(self.func, inst) {
                return None;
            }
            if !is_constant(self.func, inst) {
                self.spent += 1;
            }
            self.hoisted.push(inst);
        }
        if self.spent > BUDGET {
            return None;
        }
        let made = self.branch(last)?;
        self.seen.insert(block, Some(made));
        Some(made)
    }

    fn branch(&mut self, last: Inst) -> Option<usize> {
        match self.func.dfg.insts[last] {
            InstructionData::Jump { destination, .. } => self.edge(destination),
            InstructionData::Brif { arg, blocks: [taken, otherwise], .. } => {
                let yes = self.edge(taken)?;
                let no = self.edge(otherwise)?;
                Some(self.push(Node::Branch(arg, yes, no)))
            }
            _ => None,
        }
    }
}

fn distinct(func: &Function, value: Value) -> Distinct {
    match constant(func, value) {
        Some(bits) => Distinct::Constant(bits),
        None => Distinct::Named(func.dfg.resolve_aliases(value)),
    }
}

fn negates(func: &Function, negated: Value, value: Value) -> bool {
    let ValueDef::Result(inst, _) = func.dfg.value_def(func.dfg.resolve_aliases(negated)) else { return false };
    match func.dfg.insts[inst] {
        InstructionData::Unary { opcode: Opcode::Ineg, arg } => arg == value,
        InstructionData::Binary { opcode: Opcode::Isub, args: [zero, arg] } if constant(func, zero) == Some(0) => arg == value,
        InstructionData::Binary { opcode: Opcode::Isub, args: [b, a] } => {
            let ValueDef::Result(made, _) = func.dfg.value_def(value) else { return false };
            matches!(func.dfg.insts[made], InstructionData::Binary { opcode: Opcode::Isub, args } if args == [a, b])
        }
        _ => false,
    }
}

fn absolute(func: &Function, nodes: &[Node], top: usize) -> Option<Value> {
    let Node::Branch(cond, yes, no) = nodes[top] else { return None };
    let (Node::Value(negated), Node::Value(value)) = (nodes[yes], nodes[no]) else { return None };
    let ValueDef::Result(test, _) = func.dfg.value_def(cond) else { return None };
    let InstructionData::IntCompare { opcode: Opcode::Icmp, args: [tested, zero], cond: IntCC::SignedLessThan } = func.dfg.insts[test]
    else {
        return None;
    };
    (tested == value && constant(func, zero) == Some(0) && negates(func, negated, value)).then_some(value)
}

fn chooses_an_address(func: &Function, join: Block) -> bool {
    let [chosen] = func.dfg.block_params(join) else { return false };
    let mut offset: HashSet<Value> = HashSet::from_iter([*chosen]);
    let mut grew = true;
    while grew {
        grew = false;
        for block in func.layout.blocks() {
            for inst in func.layout.block_insts(block) {
                let moved = match func.dfg.insts[inst] {
                    InstructionData::Binary { opcode: Opcode::Iadd, args: [a, b] } => offset.contains(&a) || offset.contains(&b),
                    InstructionData::Binary { opcode: Opcode::Isub, args: [base, _] } => offset.contains(&base),
                    _ => false,
                };
                if moved {
                    grew |= offset.insert(func.dfg.first_result(inst));
                }
            }
        }
    }
    func.layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .any(|inst| address_of(func, inst).is_some_and(|address| offset.contains(&address)))
}

fn tree(func: &Function, entries: &HashMap<Block, Vec<Block>>, root: Block) -> Option<Tree> {
    if func.layout.is_cold(root) {
        return None;
    }
    let last = func.layout.last_inst(root)?;
    if !matches!(func.dfg.insts[last], InstructionData::Brif { .. }) {
        return None;
    }
    let mut walk = Walk {
        func,
        join: None,
        nodes: Vec::new(),
        seen: HashMap::default(),
        hoisted: Vec::new(),
        blocks: Vec::new(),
        passing: Vec::new(),
        spent: 0,
    };
    walk.seen.insert(root, None);
    let top = walk.branch(last)?;
    let found: HashSet<Distinct> = walk
        .nodes
        .iter()
        .filter_map(|node| match node {
            Node::Value(value) => Some(distinct(func, *value)),
            Node::Branch(..) => None,
        })
        .collect();
    let made = match absolute(func, &walk.nodes, top) {
        Some(value) => Made::Absolute(value),
        None if found.len() >= FEWEST_VALUES => Made::Selects,
        None if found.len() == 2 && walk.join.is_some_and(|join| chooses_an_address(func, join)) => Made::Selects,
        None => return None,
    };
    let removed: Vec<Block> = walk.blocks.iter().chain(&walk.passing).copied().collect();
    let inside: HashSet<Block> = std::iter::once(root).chain(removed.iter().copied()).collect();
    if !removed.iter().all(|block| entries[block].iter().all(|from| inside.contains(from))) {
        return None;
    }
    Some(Tree { root, join: walk.join?, nodes: walk.nodes, top, made, hoisted: walk.hoisted, removed })
}

fn chosen(cursor: &mut FuncCursor<'_>, nodes: &[Node], at: usize, made: &mut HashMap<usize, Value>) -> Value {
    if let Some(&value) = made.get(&at) {
        return value;
    }
    let value = match nodes[at] {
        Node::Value(value) => value,
        Node::Branch(cond, yes, no) => {
            let yes = chosen(cursor, nodes, yes, made);
            let no = chosen(cursor, nodes, no, made);
            cursor.ins().select(cond, yes, no)
        }
    };
    made.insert(at, value);
    value
}

fn apply(func: &mut Function, tree: &Tree) {
    let last = func.layout.last_inst(tree.root).expect("a choice's root ends in its branch");
    for &inst in &tree.hoisted {
        func.layout.remove_inst(inst);
        func.layout.insert_inst(inst, last);
    }
    let mut cursor = FuncCursor::new(func).at_inst(last);
    let value = match tree.made {
        Made::Absolute(value) => cursor.ins().iabs(value),
        Made::Selects => chosen(&mut cursor, &tree.nodes, tree.top, &mut HashMap::default()),
    };
    func.replace(last).jump(tree.join, &[BlockArg::Value(value)]);
    for &block in &tree.removed {
        while let Some(inst) = func.layout.first_inst(block) {
            func.layout.remove_inst(inst);
        }
        func.layout.remove_block(block);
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

    use super::select_choices;

    fn answer(func: &Function, args: &[i32]) -> i32 {
        let mut store = FunctionStore::default();
        store.add(func.name.to_string(), func);
        let mut interpreter = Interpreter::new(InterpreterState::default().with_function_store(store));
        let args: Vec<DataValue> = args.iter().map(|&arg| DataValue::I32(arg)).collect();
        match interpreter.call_by_name(&func.name.to_string(), &args).expect("the function runs in the interpreter") {
            ControlFlow::Return(results) => match results[0] {
                DataValue::I32(value) => value,
                ref other => panic!("an i32 result, got {other:?}"),
            },
            _ => panic!("the function returns"),
        }
    }

    fn branches(func: &Function) -> usize {
        func.layout
            .blocks()
            .flat_map(|block| func.layout.block_insts(block))
            .filter(|&inst| func.dfg.insts[inst].opcode() == Opcode::Brif)
            .count()
    }

    fn selected(text: &str, inputs: &[&[i32]]) -> (usize, usize, Vec<i32>) {
        let mut func = cranelift_reader::parse_functions(text).expect("the test's CLIF parses").remove(0);
        let before: Vec<i32> = inputs.iter().map(|args| answer(&func, args)).collect();
        let count = select_choices(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function with its choices as selects passes the verifier");
        let after: Vec<i32> = inputs.iter().map(|args| answer(&func, args)).collect();
        assert_eq!(after, before, "a choice taken as selects keeps its answers");
        (count, branches(&func), after)
    }

    fn clamped(high: &str) -> String {
        format!(
            "
function u0:0(i32) -> i32 {{
block0(v0: i32):
    v1 = iconst.i32 0
    v2 = icmp slt v0, v1
    brif v2, block1, block2

block1:
    v3 = iconst.i32 0
    jump block5(v3)

block2:
    v4 = iconst.i32 255
    v5 = icmp sgt v0, v4
    brif v5, block3, block4

block3:
    jump block6({high})

block4:
    jump block6(v0)

block6(v6: i32):
    jump block5(v6)

block5(v7: i32):
    return v7
}}
"
        )
    }

    fn partitioned(join: &str) -> String {
        format!(
            "
function u0:0(i32) -> i32 {{
    ss0 = explicit_slot 8
    ss1 = explicit_slot 8

block0(v0: i32):
    v1 = stack_addr.i64 ss0
    v2 = stack_addr.i64 ss1
    v15 = iconst.i32 0
    store v15, v1
    store v15, v2+4
    v3 = iconst.i32 10
    v4 = icmp slt v0, v3
    brif v4, block1, block2

block1:
    jump block3(v1)

block2:
    v5 = iconst.i64 4
    v6 = iadd v2, v5
    jump block3(v6)

block3(v7: i64):
    {join}
}}
"
        )
    }

    #[test]
    fn a_choice_of_two_pointers_a_store_writes_through_is_a_select_and_one_only_compared_keeps_its_branch() {
        let inputs: &[&[i32]] = &[&[3], &[20]];
        let stored = "store v0, v7\n    v10 = load.i32 v1\n    v11 = load.i32 v2+4\n    v12 = iadd v10, v11\n    return v12";
        assert_eq!(selected(&partitioned(stored), inputs), (1, 0, vec![3, 20]), "the value goes to whichever slot was chosen");
        let compared = "v13 = icmp eq v7, v1\n    v14 = uextend.i32 v13\n    return v14";
        assert_eq!(selected(&partitioned(compared), inputs), (0, 1, vec![1, 0]), "nothing reads or writes through the chosen pointer");
    }

    #[test]
    fn a_clamp_between_two_bounds_is_selects_and_a_choice_of_two_values_keeps_its_branches() {
        let inputs: &[&[i32]] = &[&[-5], &[100], &[300]];
        assert_eq!(selected(&clamped("v4"), inputs), (1, 0, vec![0, 100, 255]), "the clamp chooses among zero, the value and 255");
        assert_eq!(selected(&clamped("v0"), inputs), (0, 2, vec![0, 100, 300]), "a floor at zero chooses between zero and the value");
    }

    fn signed_distance(negated: &str) -> String {
        format!(
            "
function u0:0(i32) -> i32 {{
block0(v0: i32):
    v1 = iconst.i32 3
    v2 = isub v0, v1
    v3 = iconst.i32 0
    v4 = icmp slt v2, v3
    brif v4, block1, block2

block1:
    v5 = {negated}
    jump block3(v5)

block2:
    jump block3(v2)

block3(v6: i32):
    return v6
}}
"
        )
    }

    #[test]
    fn a_value_or_its_negation_chosen_by_its_sign_is_its_absolute_value_and_any_other_pair_keeps_its_branch() {
        let inputs: &[&[i32]] = &[&[-4], &[10]];
        assert_eq!(selected(&signed_distance("isub v1, v0"), inputs), (1, 0, vec![7, 7]), "three minus the value negates the value minus three");
        assert_eq!(selected(&signed_distance("iadd v1, v0"), inputs), (0, 1, vec![-1, 7]), "three plus the value is not its negation");
    }

    fn paeth_like(entered: &str) -> String {
        format!(
            "
function u0:0(i32, i32) -> i32 {{
block0(v0: i32, v1: i32):
    v20 = iconst.i32 100
    v21 = icmp sgt v0, v20
    brif v21, block10, block11

block10:
    v22 = {entered}
    jump block5

block11:
    v2 = icmp sle v0, v1
    brif v2, block1, block2

block1:
    v3 = iconst.i32 10
    v4 = icmp sle v0, v3
    brif v4, block3, block4

block3:
    jump block9(v0)

block4:
    jump block5

block2:
    jump block5

block5:
    v5 = iconst.i32 20
    v6 = icmp sle v1, v5
    brif v6, block6, block7

block6:
    jump block8(v1)

block7:
    v7 = iconst.i32 7
    jump block8(v7)

block8(v8: i32):
    jump block9(v8)

block9(v9: i32):
    return v9
}}
"
        )
    }

    #[test]
    fn a_choice_whose_two_guards_share_one_else_is_selects_unless_that_else_is_entered_from_outside() {
        let inputs: &[&[i32]] = &[&[3, 5], &[12, 15], &[30, 25]];
        assert_eq!(selected(&paeth_like("iadd v0, v1"), inputs), (1, 0, vec![3, 15, 7]), "every way into the shared else is a part of the choice");
        assert_eq!(selected(&paeth_like("sdiv v0, v1"), inputs), (0, 4, vec![3, 15, 7]), "a division on the way into the else keeps it apart");
    }
}
