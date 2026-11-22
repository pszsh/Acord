use cranelift_codegen::FxHashMap;
use cranelift_codegen::dominator_tree::DominatorTree;
use cranelift_codegen::flowgraph::ControlFlowGraph;
use cranelift_codegen::ir::pcc::{ArrayLayout, Fact};
use cranelift_codegen::ir::{Block, BlockArg, Function, Inst, InstructionData, MemoryType, Value};

use crate::condition::{when_false, when_true, Atom};
use crate::define::Checker;
use crate::differences::Node;
use crate::state::{Mark, Place, Points, State, NEARBY};
use crate::{Callees, Refusal, Rule};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Term {
    Node(Node),
    Length(Value),
    Capacity(Value),
}

type Bound = (Term, Term, i64);

const CONSTANTS_OFFERED: usize = 3;

#[derive(Clone, Debug, PartialEq)]
enum Held {
    Array { layout: ArrayLayout, k: i64, nullable: bool, lent: bool },
    Mem { ty: MemoryType, low: i64, high: i64, nullable: bool },
    Null(i64),
}

#[derive(Default)]
struct Candidates {
    bounds: FxHashMap<Value, Vec<Bound>>,
    rejected: cranelift_codegen::FxHashSet<(Value, Bound)>,
    constants: FxHashMap<(Value, Term, Term), Vec<i64>>,
    block_bounds: FxHashMap<Block, Vec<(Node, Node, i64)>>,
    block_rejected: cranelift_codegen::FxHashSet<(Block, (Node, Node, i64))>,
    block_constants: FxHashMap<(Block, Node, Node), Vec<i64>>,
    held: FxHashMap<Value, Option<Held>>,
    whole: FxHashMap<Value, bool>,
    exact: FxHashMap<Value, bool>,
    changed: bool,
    version: u64,
    reached: cranelift_codegen::FxHashSet<Block>,
    capped: cranelift_codegen::FxHashSet<(Value, Term, Term)>,
    granted: cranelift_codegen::FxHashSet<(Value, Term, Term)>,
    spent: cranelift_codegen::FxHashSet<(Value, Term, Term)>,
    retried: bool,
    loosest_rejected: FxHashMap<(Value, Term, Term), i64>,
}

impl Candidates {
    fn touch(&mut self) {
        self.changed = true;
        self.version += 1;
    }
}

const SETTLED_WITHIN: u32 = 8;
const CROWDED: usize = 32;
const OFFERED: usize = 128;
const KEPT: usize = 256;

pub fn check_function(func: &Function, callees: &dyn Callees) -> Result<(), Refusal> {
    let entry = func.layout.entry_block().ok_or_else(|| Refusal { rule: Rule::R1, at: String::new(), why: "a function with no entry block".to_string() })?;
    let cfg = ControlFlowGraph::with_function(func);
    let domtree = DominatorTree::with_function(func, &cfg);
    let mut candidates = Candidates::default();
    let mut walks = 0;
    let started = std::time::Instant::now();
    let mut earliest: Option<Refusal> = None;
    loop {
        walks += 1;
        candidates.changed = false;
        let opened: Vec<(Value, Term, Term)> = candidates.granted.iter().filter(|pair| !candidates.spent.contains(pair)).copied().collect();
        let outcome = walk(func, callees, entry, &cfg, &domtree, &mut candidates);
        candidates.spent.extend(opened);
        if let Err(refusal) = &outcome {
            earliest.get_or_insert_with(|| refusal.clone());
        }
        if !candidates.changed && !candidates.capped.is_empty() {
            let waiting: Vec<(Value, Term, Term)> = candidates.capped.drain().filter(|pair| !candidates.granted.contains(pair)).collect();
            if !waiting.is_empty() {
                candidates.granted.extend(waiting);
                candidates.touch();
                continue;
            }
        }
        if !candidates.changed && !candidates.retried && (!candidates.rejected.is_empty() || !candidates.block_rejected.is_empty()) {
            candidates.retried = true;
            candidates.rejected.clear();
            candidates.loosest_rejected.clear();
            candidates.block_rejected.clear();
            candidates.touch();
            continue;
        }
        if !candidates.changed {
            if std::env::var_os("COUNT_IR_STATS").is_some() {
                eprintln!("STATS {} {} blocks {} values {walks} walks {:?}", func.name, func.layout.blocks().count(), func.dfg.num_values(), started.elapsed());
            }
            if std::env::var_os("COUNT_IR_DEBUG").is_some() {
                eprintln!("DEBUG {} blocks, {} values, {walks} walks", func.layout.blocks().count(), func.dfg.num_values());
            }
            if let (Err(last), true) = (&outcome, std::env::var_os("COUNT_IR_DEBUG").is_some()) {
                eprintln!("DEBUG final refusal: {last}");
            }
            return outcome.map_err(|last| earliest.unwrap_or(last));
        }
    }
}

enum Step {
    Enter(Block),
    Leave(Mark, usize, usize),
    Settle(Block, Mark, usize, usize, u64, u32),
}

fn body_of(cfg: &ControlFlowGraph, domtree: &DominatorTree, header: Block) -> cranelift_codegen::FxHashSet<Block> {
    let mut body: cranelift_codegen::FxHashSet<Block> = [header].into_iter().collect();
    let mut pending: Vec<Block> = cfg.pred_iter(header).map(|pred| pred.block).filter(|&pred| domtree.block_dominates(header, pred)).collect();
    while let Some(block) = pending.pop() {
        if body.insert(block) {
            pending.extend(cfg.pred_iter(block).map(|pred| pred.block));
        }
    }
    body
}

fn walk(func: &Function, callees: &dyn Callees, entry: Block, cfg: &ControlFlowGraph, domtree: &DominatorTree, candidates: &mut Candidates) -> Result<(), Refusal> {
    candidates.reached.clear();
    let mut checker = Checker { state: State::new(func), callees, pending: Vec::new(), settling: Vec::new(), unfilled: Vec::new(), statuses: Vec::new(), vouched: Vec::new() };
    let rank: FxHashMap<Block, usize> = domtree.cfg_rpo().enumerate().map(|(at, &block)| (block, at)).collect();
    let mut children: FxHashMap<Block, Vec<Block>> = FxHashMap::default();
    for &block in domtree.cfg_rpo() {
        if let Some(idom) = domtree.idom(block) {
            children.entry(idom).or_default().push(block);
        }
    }
    for below in children.values_mut() {
        below.sort_by_key(|child| std::cmp::Reverse(rank[child]));
    }
    let bodies: FxHashMap<Block, cranelift_codegen::FxHashSet<Block>> = domtree
        .cfg_rpo()
        .copied()
        .filter(|&block| cfg.pred_iter(block).any(|pred| domtree.block_dominates(block, pred.block)))
        .map(|header| (header, body_of(cfg, domtree, header)))
        .collect();
    let mut first: Option<Refusal> = None;
    let mut steps = vec![Step::Enter(entry)];
    let below = |block: Block, inside: Option<bool>| -> Vec<Block> {
        let all = children.get(&block).cloned().unwrap_or_default();
        match (inside, bodies.get(&block)) {
            (Some(wanted), Some(body)) => all.into_iter().filter(|child| body.contains(child) == wanted).collect(),
            _ => all,
        }
    };
    while let Some(step) = steps.pop() {
        match step {
            Step::Leave(mark, pending, statuses) => {
                checker.state.restore(mark);
                checker.pending.truncate(pending);
                checker.statuses.truncate(statuses);
            }
            Step::Settle(block, mark, pending, statuses, version, tries) => {
                if candidates.version == version || tries >= SETTLED_WITHIN {
                    continue;
                }
                checker.state.restore(mark);
                checker.pending.truncate(pending);
                checker.statuses.truncate(statuses);
                checker.unfilled.clear();
                let settled_from = candidates.version;
                if let Err(refusal) = enter(&mut checker, block, entry, cfg, domtree, candidates) {
                    first.get_or_insert(refusal);
                }
                if !checker.state.consistent() {
                    continue;
                }
                steps.push(Step::Settle(block, mark, pending, statuses, settled_from, tries + 1));
                steps.extend(below(block, Some(true)).into_iter().map(Step::Enter));
            }
            Step::Enter(block) => {
                let mark = checker.state.mark();
                let (pending, statuses) = (checker.pending.len(), checker.statuses.len());
                steps.push(Step::Leave(mark, pending, statuses));
                checker.unfilled.clear();
                let entered_at = candidates.version;
                if let Err(refusal) = enter(&mut checker, block, entry, cfg, domtree, candidates) {
                    first.get_or_insert(refusal);
                }
                if !checker.state.consistent() {
                    continue;
                }
                match bodies.contains_key(&block) {
                    true => {
                        steps.extend(below(block, Some(false)).into_iter().map(Step::Enter));
                        steps.push(Step::Settle(block, mark, pending, statuses, entered_at, 0));
                        steps.extend(below(block, Some(true)).into_iter().map(Step::Enter));
                    }
                    false => steps.extend(below(block, None).into_iter().map(Step::Enter)),
                }
            }
        }
    }
    match first {
        Some(refusal) => Err(refusal),
        None => Ok(()),
    }
}

fn single_edge(func: &Function, cfg: &ControlFlowGraph, domtree: &DominatorTree, block: Block) -> Option<Vec<Atom>> {
    let mut preds = cfg.pred_iter(block);
    let pred = preds.next()?;
    if preds.next().is_some() || domtree.idom(block) != Some(pred.block) {
        return None;
    }
    let mut atoms = Vec::new();
    if let InstructionData::Brif { arg, blocks, .. } = func.dfg.insts[pred.inst] {
        let then = blocks[0].block(&func.dfg.value_lists);
        let otherwise = blocks[1].block(&func.dfg.value_lists);
        match (then == block, otherwise == block) {
            (true, false) => when_true(func, arg, &mut atoms),
            (false, true) => when_false(func, arg, &mut atoms),
            _ => {}
        }
    }
    Some(atoms)
}

fn enter(checker: &mut Checker, block: Block, entry: Block, cfg: &ControlFlowGraph, domtree: &DominatorTree, candidates: &mut Candidates) -> Result<(), Refusal> {
    let func = checker.state.func;
    if let Some(atoms) = single_edge(func, cfg, domtree, block) {
        checker.apply_all(&atoms);
    }
    if !checker.state.consistent() {
        return Ok(());
    }
    if block != entry && cfg.pred_iter(block).count() > 1 && !candidates.reached.contains(&block) {
        checker.state.bound(Node::Zero, Node::Zero, -1);
        return Ok(());
    }
    match block == entry {
        true => parameters(checker, block)?,
        false => assume(checker, block, candidates),
    }
    let mut first: Option<Refusal> = None;
    for inst in func.layout.block_insts(block) {
        if let Err(refusal) = checker.define(inst) {
            first.get_or_insert(refusal);
        }
        if func.dfg.insts[inst].opcode().is_terminator()
            && let Err(refusal) = terminate(checker, inst, cfg, domtree, candidates)
        {
            first.get_or_insert(refusal);
        }
    }
    match first {
        Some(refusal) => Err(refusal),
        None => Ok(()),
    }
}

fn parameters(checker: &mut Checker, block: Block) -> Result<(), Refusal> {
    let func = checker.state.func;
    let refuse = |why: &str| Refusal { rule: Rule::R1, at: format!("{block}"), why: why.to_string() };
    let params: Vec<Value> = func.dfg.block_params(block).to_vec();
    if params.len() != func.signature.params.len() {
        return Err(refuse("the entry block's parameters differ from the signature's"));
    }
    for (&param, abi) in params.iter().zip(&func.signature.params) {
        if checker.state.stated_fact(param).is_some() {
            return Err(Refusal { rule: Rule::R5, at: format!("{param}"), why: "a parameter states a fact of its own".to_string() });
        }
        match &abi.fact {
            Some(Fact::ArrayPointer { counted: Some(_), .. }) => return Err(refuse("a parameter may not be counted")),
            Some(fact) => {
                checker.take_fact(param, fact);
                if let (Fact::ArrayPointer { lent: true, .. }, Some(Points::Array { instance, .. })) = (fact, checker.state.points(param)) {
                    let instance = *instance as usize;
                    checker.state.instances[instance].lent = true;
                }
            }
            None => {}
        }
        if abi.value_type.is_int() && abi.fact.as_ref().is_none_or(|fact| !matches!(fact, Fact::ArrayPointer { .. } | Fact::Mem { .. })) {
            checker.state.set_exact(param);
        }
        checker.state.define(param);
    }
    Ok(())
}

fn assume(checker: &mut Checker, block: Block, candidates: &Candidates) {
    let func = checker.state.func;
    let params: Vec<Value> = func.dfg.block_params(block).to_vec();
    for &param in &params {
        match candidates.held.get(&param) {
            Some(Some(Held::Array { layout, k, nullable, lent })) => {
                let instance = checker.state.start_instance(layout.clone(), param);
                checker.state.instances[instance as usize].lent = *lent;
                checker.state.set_points(param, Some(Points::Array { instance, low: Place::at(*k), high: Place::at(*k), nullable: *nullable }));
            }
            Some(Some(Held::Mem { ty, low, high, nullable })) => {
                checker.state.set_points(param, Some(Points::Mem { ty: *ty, low: *low, high: *high, nullable: *nullable }));
            }
            _ => {}
        }
        if let Some(fact) = checker.state.stated_fact(param).cloned() {
            checker.take_fact(param, &fact);
        }
        if candidates.whole.get(&param) == Some(&true) {
            checker.state.set_whole(param);
        }
        if candidates.exact.get(&param) == Some(&true) {
            checker.state.set_exact(param);
        }

        checker.state.define(param);
    }
    for &(x, y, c) in candidates.block_bounds.get(&block).map(Vec::as_slice).unwrap_or(&[]) {
        checker.state.bound(x, y, c);
    }
    for &param in &params {
        if std::env::var_os("COUNT_IR_DEBUG").is_some() {
            eprintln!("DEBUG assume {param} at {block}: {:?}", candidates.bounds.get(&param));
        }
        for &(x, y, c) in candidates.bounds.get(&param).map(Vec::as_slice).unwrap_or(&[]) {
            if let (Some(x), Some(y)) = (inside(&checker.state, x), inside(&checker.state, y)) {
                checker.state.bound(x, y, c);
            }
        }
    }
}

fn inside(state: &State, term: Term) -> Option<Node> {
    match term {
        Term::Node(node) => Some(node),
        Term::Length(param) | Term::Capacity(param) => match state.points(param)? {
            Points::Array { instance, .. } => {
                let instance = state.current(*instance);
                Some(match term {
                    Term::Length(_) => Node::Length(instance),
                    _ => Node::Capacity(instance),
                })
            }
            _ => None,
        },
    }
}

fn terminate(checker: &mut Checker, inst: Inst, cfg: &ControlFlowGraph, domtree: &DominatorTree, candidates: &mut Candidates) -> Result<(), Refusal> {
    let func = checker.state.func;
    match func.dfg.insts[inst] {
        InstructionData::Jump { destination, .. } => {
            let target = destination.block(&func.dfg.value_lists);
            let args = arguments(func, destination.args(&func.dfg.value_lists));
            edge(checker, cfg, target, &args, &[], domtree, candidates)
        }
        InstructionData::Brif { arg, blocks, .. } => {
            let [then, otherwise] = blocks;
            let (then_block, else_block) = (then.block(&func.dfg.value_lists), otherwise.block(&func.dfg.value_lists));
            let (mut yes, mut no) = (Vec::new(), Vec::new());
            if then_block != else_block {
                when_true(func, arg, &mut yes);
                when_false(func, arg, &mut no);
            }
            let then_args = arguments(func, then.args(&func.dfg.value_lists));
            let else_args = arguments(func, otherwise.args(&func.dfg.value_lists));
            let first = edge(checker, cfg, then_block, &then_args, &yes, domtree, candidates);
            let second = edge(checker, cfg, else_block, &else_args, &no, domtree, candidates);
            first.and(second)
        }
        InstructionData::MultiAry { args, .. } => {
            let returned: Vec<Value> = args.as_slice(&func.dfg.value_lists).to_vec();
            returns(checker, inst, &returned)
        }
        _ => Ok(()),
    }
}

fn arguments(func: &Function, args: impl Iterator<Item = BlockArg>) -> Vec<Value> {
    args.map(|arg| match arg {
        BlockArg::Value(value) => func.dfg.resolve_aliases(value),
        _ => panic!("the decomposer passes only values to blocks"),
    })
    .collect()
}

fn returns(checker: &mut Checker, inst: Inst, returned: &[Value]) -> Result<(), Refusal> {
    let func = checker.state.func;
    let owed = &func.signature.returns;
    let failing = owed.len() == 2 && owed[0].fact.is_some() && owed[1].fact.is_none();
    if failing && (checker.state.constant(returned[1]).is_some_and(|flag| flag != 0) || checker.unequal(returned[1], 0)) {
        return Ok(());
    }
    for (k, (&value, abi)) in returned.iter().zip(owed).enumerate() {
        match checker.state.points(value).cloned() {
            Some(Points::Slot { .. }) => return Err(checker.refuse(Rule::R15, inst, "a stack slot's address returned")),
            Some(Points::Array { instance, .. }) if checker.state.instances[instance as usize].frame.is_some() => {
                return Err(checker.refuse(Rule::R15, inst, "a frame block returned"));
            }
            _ => {}
        }
        let Some(fact) = &abi.fact else { continue };
        if matches!(fact, Fact::ArrayPointer { counted: Some(_), .. }) {
            return Err(checker.refuse(Rule::R21, inst, "a function's own return may not be counted"));
        }
        if !checker.meets(value, fact) {
            return Err(checker.refuse(Rule::R21, inst, format!("return value {k} does not meet {fact}")));
        }
    }
    Ok(())
}

fn known_at(state: &State, domtree: &DominatorTree, func: &Function, target: Block, node: Node) -> bool {
    let value_known = |v: u32| {
        let value = Value::from_u32(v);
        if !state.defined(v) {
            return false;
        }
        let home = match func.dfg.value_def(value) {
            cranelift_codegen::ir::ValueDef::Result(inst, _) => func.layout.inst_block(inst),
            cranelift_codegen::ir::ValueDef::Param(block, _) => Some(block),
            _ => None,
        };
        home.is_some_and(|home| home != target && domtree.block_dominates(home, target))
    };
    match node {
        Node::Zero | Node::FloatConst(_) => true,
        Node::Value(v) | Node::Float(v) => value_known(v),
        Node::Length(i) | Node::Capacity(i) => {
            let instance = &state.instances[i as usize];
            instance.next.is_none() && value_known(instance.root.as_u32())
        }
        Node::Sum(_) => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn edge(checker: &mut Checker, cfg: &ControlFlowGraph, target: Block, args: &[Value], atoms: &[Atom], domtree: &DominatorTree, candidates: &mut Candidates) -> Result<(), Refusal> {
    let func = checker.state.func;
    let params: Vec<Value> = func.dfg.block_params(target).to_vec();
    let mark = checker.state.mark();
    let pending = checker.pending.len();
    let statuses = checker.statuses.len();
    checker.apply_all(atoms);
    let merged = cfg.pred_iter(target).count() > 1;
    if checker.state.consistent() {
        candidates.reached.insert(target);
    }
    if checker.state.consistent() && merged {
        invariants(checker, target, mark.bounds, domtree, candidates);
    }
    let crowded = cfg.pred_iter(target).count() > CROWDED;
    let outcome = if checker.state.consistent() { pass(checker, target, &params, args, domtree, candidates, crowded) } else { Ok(()) };
    checker.state.restore(mark);
    checker.pending.truncate(pending);
    checker.statuses.truncate(statuses);
    outcome
}

fn invariants(checker: &mut Checker, target: Block, before: usize, domtree: &DominatorTree, candidates: &mut Candidates) {
    let func = checker.state.func;
    let held = candidates.block_bounds.get(&target).cloned();
    let mut kept = Vec::new();
    if let Some(held) = &held {
        for &(x, y, c) in held {
            match checker.confirmed(x, y, c) {
                true => kept.push((x, y, c)),
                false => {
                    candidates.block_rejected.insert((target, (x, y, c)));
                    candidates.touch();
                }
            }
        }
    }
    let stated: Vec<(Node, Node, i64)> = checker.state.differences.since(before).to_vec();
    for bound in stated {
        let (x, y, c) = bound;
        let known = |n: Node| known_at(&checker.state, domtree, func, target, n);
        if !known(x) || !known(y) || candidates.block_rejected.contains(&(target, bound)) || kept.contains(&bound) {
            continue;
        }
        let offered = candidates.block_constants.entry((target, x, y)).or_default();
        if !offered.contains(&c) {
            if offered.len() >= CONSTANTS_OFFERED {
                continue;
            }
            offered.push(c);
        }
        kept.push(bound);
        candidates.touch();
    }
    if held.is_none() {
        candidates.touch();
    }
    candidates.block_bounds.insert(target, kept);
}

fn pass(checker: &mut Checker, target: Block, params: &[Value], args: &[Value], domtree: &DominatorTree, candidates: &mut Candidates, crowded: bool) -> Result<(), Refusal> {
    let func = checker.state.func;
    let mut first = None;
    for (&param, &arg) in params.iter().zip(args) {
        if let Some(fact) = checker.state.stated_fact(param).cloned()
            && !checker.meets(arg, &fact)
        {
            first.get_or_insert(Refusal { rule: Rule::R11, at: format!("{target}({param})"), why: format!("an argument {arg} that does not meet {fact}") });
        }
        let offered = held(&checker.state, arg);
        match candidates.held.get(&param).cloned() {
            None => {
                if std::env::var_os("COUNT_IR_DEBUG").is_some() {
                    eprintln!("DEBUG first {param} at {target}: offered {offered:?} from {arg}");
                }
                candidates.held.insert(param, offered);
                candidates.touch();
            }
            Some(Some(held)) => match offered.and_then(|offered| widened(&held, &offered)) {
                Some(wider) if wider == held => {}
                Some(wider) => {
                    candidates.held.insert(param, Some(wider));
                    candidates.touch();
                }
                None => {
                    if std::env::var_os("COUNT_IR_DEBUG").is_some() {
                        eprintln!("DEBUG unheld {param} at {target}: held {held:?} offered {:?} from {arg} points {:?}", self::held(&checker.state, arg), checker.state.points(arg));
                    }
                    candidates.held.insert(param, None);
                    candidates.touch();
                }
            },
            Some(None) => {}
        }
        let mut moved = false;
        let exact = checker.settled(arg);
        if !exact && std::env::var_os("COUNT_IR_DEBUG").is_some() && checker.state.func.dfg.value_type(arg).is_int() {
            let definition = match checker.state.func.dfg.value_def(arg) {
                cranelift_codegen::ir::ValueDef::Result(i, _) => checker.state.func.dfg.display_inst(i).to_string(),
                other => format!("{other:?}"),
            };
            let operands: Vec<(Value, Option<i64>, Option<i64>, bool)> = match checker.state.func.dfg.value_def(arg) {
                cranelift_codegen::ir::ValueDef::Result(i, _) => checker.state.func.dfg.inst_args(i).iter().map(|&a| { let a = checker.state.func.dfg.resolve_aliases(a); (a, checker.least(a), checker.most(a), checker.state.exact(a)) }).collect(),
                _ => Vec::new(),
            };
            eprintln!("DEBUG inexact {arg} into {param} at {target}: `{definition}` operands {operands:?}");
        }
        for (map, has) in [(&mut candidates.whole, checker.state.whole(arg)), (&mut candidates.exact, exact)] {
            match map.get(&param) {
                None => {
                    map.insert(param, has);
                    moved = true;
                }
                Some(true) if !has => {
                    map.insert(param, false);
                    moved = true;
                }
                _ => {}
            }
        }
        if moved {
            candidates.touch();
        }
    }
    let substitute = |state: &State, term: Term| -> Option<Node> {
        let mapped = |param: Value| params.iter().position(|&p| p == param).map(|at| args[at]);
        match term {
            Term::Node(Node::Value(v)) => Some(Node::Value(mapped(Value::from_u32(v)).map_or(v, Value::as_u32))),
            Term::Node(Node::Float(v)) => Some(Node::Float(mapped(Value::from_u32(v)).map_or(v, Value::as_u32))),
            Term::Node(node) => Some(node),
            Term::Length(param) | Term::Capacity(param) => {
                let arg = mapped(param)?;
                if state.points(arg).is_none() && state.constant(arg).is_some() {
                    return Some(Node::Zero);
                }
                match state.points(arg)? {
                    Points::Array { instance, .. } => {
                        let instance = state.current(*instance);
                        Some(match term {
                            Term::Length(_) => Node::Length(instance),
                            _ => Node::Capacity(instance),
                        })
                    }
                    _ => None,
                }
            }
        }
    };
    for &param in params.iter().filter(|_| !crowded) {
        let first_edge = !candidates.bounds.contains_key(&param);
        let held_bounds = candidates.bounds.get(&param).cloned().unwrap_or_default();
        if std::env::var_os("COUNT_IR_STATS").is_some() && held_bounds.len() > 200 {
            eprintln!("STATS {param} at {target} holds {} candidates", held_bounds.len());
        }
        let mut kept = Vec::with_capacity(held_bounds.len());
        for (x, y, c) in held_bounds {
            let holds = match (substitute(&checker.state, x), substitute(&checker.state, y)) {
                (Some(sx), Some(sy)) => checker.confirmed(sx, sy, c),
                _ => false,
            };
            match holds {
                true => kept.push((x, y, c)),
                false => {
                    if std::env::var_os("COUNT_IR_DEBUG").is_some() {
                        let (sx, sy) = (substitute(&checker.state, x), substitute(&checker.state, y));
                        let tight = match (sx, sy) {
                            (Some(a), Some(b)) => checker.state.tightest(a, b),
                            _ => None,
                        };
                        eprintln!("DEBUG reject {param}: {:?} at an edge to {target} as {sx:?} - {sy:?} <= {tight:?}", (x, y, c));
                    }
                    candidates.rejected.insert((param, (x, y, c)));
                    let loosest = candidates.loosest_rejected.entry((param, x, y)).or_insert(c);
                    *loosest = (*loosest).max(c);
                    candidates.touch();
                }
            }
        }
        let at = params.iter().position(|&p| p == param).expect("the parameter is the target's");
        checker.refresh_sums_of(args[at]);
        let offered_now = offers(checker, target, params, args, param, domtree, first_edge);
        if std::env::var_os("COUNT_IR_DEBUG").is_some() {
            eprintln!("DEBUG offers {param} at {target} in {} first {first_edge}: {offered_now:?} kept {kept:?}", func.name);
        }
        for bound in offered_now {
            if kept.len() >= KEPT {
                break;
            }
            let (x, y, c) = bound;
            if candidates.rejected.contains(&(param, bound)) || kept.contains(&bound) {
                continue;
            }
            let pair = (param, x, y);
            if candidates.loosest_rejected.get(&pair).is_some_and(|&rejected| rejected >= c) {
                continue;
            }
            let offered = candidates.constants.entry(pair).or_default();
            if !offered.contains(&c) {
                if offered.len() >= CONSTANTS_OFFERED {
                    match candidates.granted.contains(&pair) && !candidates.spent.contains(&pair) {
                        true => {}
                        false => {
                            candidates.capped.insert(pair);
                            continue;
                        }
                    }
                }
                let offered = candidates.constants.entry(pair).or_default();
                offered.push(c);
            }
            kept.push(bound);
            candidates.touch();
        }
        if first_edge {
            candidates.touch();
        }
        candidates.bounds.insert(param, kept);
    }
    let _ = func;
    match first {
        Some(refusal) => Err(refusal),
        None => Ok(()),
    }
}

fn held(state: &State, arg: Value) -> Option<Held> {
    let Some(points) = state.points(arg) else {
        return state.constant(arg).map(Held::Null);
    };
    match points {
        Points::Array { instance, low, high, nullable } if low == high && low.index.is_none() => {
            let instance = state.current(*instance);
            (state.instances[instance as usize].frame.is_none()).then(|| Held::Array { layout: state.layout(instance).clone(), k: low.k, nullable: *nullable, lent: state.lent(instance) })
        }
        Points::Mem { ty, low, high, nullable } => Some(Held::Mem { ty: *ty, low: *low, high: *high, nullable: *nullable }),
        _ => None,
    }
}

fn widened(held: &Held, offered: &Held) -> Option<Held> {
    match (held, offered) {
        (Held::Array { layout: a, k: ka, nullable: na, lent: la }, Held::Array { layout: b, k: kb, nullable: nb, lent: lb }) => {
            let alike = a.header == b.header && a.stride == b.stride && a.length_offset == b.length_offset && a.capacity_offset == b.capacity_offset && a.elements == b.elements;
            (alike && ka == kb).then(|| Held::Array {
                layout: ArrayLayout { longest: a.longest.max(b.longest), shortest: a.shortest.min(b.shortest), ..a.clone() },
                k: *ka,
                nullable: *na || *nb,
                lent: *la && *lb,
            })
        }
        (Held::Mem { ty: ta, low: la, high: ha, nullable: na }, Held::Mem { ty: tb, low: lb, high: hb, nullable: nb }) if ta == tb => {
            Some(Held::Mem { ty: *ta, low: *la.min(lb), high: *ha.max(hb), nullable: *na || *nb })
        }
        (Held::Array { layout, k, lent, .. }, Held::Null(c)) | (Held::Null(c), Held::Array { layout, k, lent, .. }) if c == k => {
            Some(Held::Array { layout: ArrayLayout { shortest: 0, ..layout.clone() }, k: *k, nullable: true, lent: *lent })
        }
        (Held::Null(a), Held::Null(b)) if a == b => Some(Held::Null(*a)),
        _ => None,
    }
}

fn offers(checker: &mut Checker, target: Block, params: &[Value], args: &[Value], param: Value, domtree: &DominatorTree, first_edge: bool) -> Vec<Bound> {
    let func = checker.state.func;
    let at = params.iter().position(|&p| p == param).expect("the parameter is the target's");
    let arg = args[at];
    let back = |node: Node| -> Option<Term> {
        let as_param = |value: u32| args.iter().position(|a| a.as_u32() == value).map(|at| params[at]);
        match node {
            Node::Value(v) => match as_param(v) {
                Some(p) => Some(Term::Node(Node::Value(p.as_u32()))),
                None => known_at(&checker.state, domtree, func, target, node).then_some(Term::Node(node)),
            },
            Node::Float(v) => match as_param(v) {
                Some(p) => Some(Term::Node(Node::Float(p.as_u32()))),
                None => known_at(&checker.state, domtree, func, target, node).then_some(Term::Node(node)),
            },
            Node::Length(i) | Node::Capacity(i) => {
                let rooted = args.iter().position(|&a| matches!(checker.state.points(a), Some(Points::Array { instance, .. }) if checker.state.current(*instance) == i));
                match rooted {
                    Some(at) if held(&checker.state, args[at]).is_some() => Some(match node {
                        Node::Length(_) => Term::Length(params[at]),
                        _ => Term::Capacity(params[at]),
                    }),
                    _ => known_at(&checker.state, domtree, func, target, node).then_some(Term::Node(node)),
                }
            }
            Node::Zero | Node::FloatConst(_) => Some(Term::Node(node)),
            Node::Sum(_) => None,
        }
    };
    let mut starts: Vec<(Node, Term)> = Vec::new();
    match checker.state.points(arg).cloned() {
        Some(Points::Array { instance, .. }) if held(&checker.state, arg).is_some() => {
            let instance = checker.state.current(instance);
            starts.push((Node::Length(instance), Term::Length(param)));
            starts.push((Node::Capacity(instance), Term::Capacity(param)));
        }
        Some(_) => {}
        None if func.dfg.value_type(arg).is_float() => {
            starts.push((Node::Float(arg.as_u32()), Term::Node(Node::Float(param.as_u32()))));
            if checker.state.exact(arg) {
                starts.push((Node::Value(arg.as_u32()), Term::Node(Node::Value(param.as_u32()))));
            }
        }
        None => starts.push((Node::Value(arg.as_u32()), Term::Node(Node::Value(param.as_u32())))),
    }
    let mut offered = Vec::new();
    for (start, this) in starts {
        let reach = |reversed: bool| {
            let mut near = checker.state.differences.adjacent(start, reversed);
            if first_edge {
                let absolute = match reversed {
                    false => checker.state.differences.tightest_within(Node::Zero, start, NEARBY),
                    true => checker.state.differences.tightest_within(start, Node::Zero, NEARBY),
                };
                if let Some(c) = absolute {
                    near.push((Node::Zero, c));
                }
            }
            near
        };
        for (reversed, reached) in [(false, reach(false)), (true, reach(true))] {
            for (node, c) in reached {
                if node == start {
                    continue;
                }
                let Some(other) = back(node) else { continue };
                if other == this {
                    continue;
                }
                offered.push(match reversed {
                    false => (other, this, c),
                    true => (this, other, c),
                });
            }
        }
    }
    let rank = |term: &Term| match term {
        Term::Node(Node::Zero) => 0,
        Term::Length(_) | Term::Capacity(_) => 1,
        _ => 2,
    };
    offered.sort_by_key(|(x, y, _)| rank(x).min(rank(y)));
    offered.dedup();
    offered.truncate(OFFERED);
    offered
}

fn read_through_a_maybe_null(guard: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 up to 0x100, 0), i64, i64) -> i64 {{
block0(v0: i64, v1: i64, v2: i64):
    v3 = iconst.i64 0
    brif v1, block1, block2(v3, v3)

block1:
    v4 = load.i64 notrap aligned v0+8
    jump block2(v0, v4)

block2(v5: i64, v6: i64):
    v7 = icmp {guard} v2, v6
    brif v7, block3, block4

block3:
    v8 = iconst.i64 3
    v9 = ishl v2, v8
    v10 = iconst.i64 32
    v11 = iadd v5, v10
    v12 = iadd v11, v9
    v13 = load.i64 notrap aligned v12
    return v13

block4:
    return v3
}}
"
    )
}

#[sapling::seed(held)]
fn a_null_joined_with_an_array_is_read_only_inside_the_length_that_is_zero_when_null() -> Result<(), String> {
    crate::accepted(&read_through_a_maybe_null("ult"))
}

#[sapling::breaks(a_null_joined_with_an_array_is_read_only_inside_the_length_that_is_zero_when_null)]
fn a_read_through_a_maybe_null_guarded_only_against_a_negative_index() -> Result<(), String> {
    crate::accepted(&read_through_a_maybe_null("sge"))
}

fn unreachable_merge(first: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 up to 0x100, 0), i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 0
    v3 = icmp slt v1, v2
    brif v3, block1, block4

block1:
    v4 = icmp {first} v1, v2
    brif v4, block3(v1), block4

block3(v5: i64):
    v6 = iconst.i64 3
    v7 = ishl v5, v6
    v8 = iadd v0, v7
    v9 = load.i64 notrap aligned v8+32
    return v9

block4:
    return v2
}}
"
    )
}

#[sapling::seed(enter)]
fn a_block_whose_one_edge_contradicts_its_scope_is_not_checked() -> Result<(), String> {
    crate::accepted(&unreachable_merge("sgt"))
}

#[sapling::breaks(a_block_whose_one_edge_contradicts_its_scope_is_not_checked)]
fn the_same_block_entered_on_an_edge_that_can_be_taken() -> Result<(), String> {
    crate::accepted(&unreachable_merge("slt"))
}

fn holds_word_read(lent: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 1 * len at 8 cap at 16 up to 0x100 of text, 0{lent})) -> i64 {{
block0(v0: i64):
    v1 = load.i64 notrap aligned readonly can_move v0+24
    return v1
}}
"
    )
}

#[sapling::seed(parameters)]
fn a_lent_parameters_holds_word_may_be_read_as_read_only() -> Result<(), String> {
    crate::accepted(&holds_word_read(", lent"))
}

#[sapling::breaks(a_lent_parameters_holds_word_may_be_read_as_read_only)]
fn a_taken_parameters_holds_word_read_as_read_only() -> Result<(), String> {
    crate::accepted(&holds_word_read(""))
}

fn first_element_stored(lent: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 from 1 up to 0x100, 0{lent}), i64) -> i64 {{
block0(v0: i64, v1: i64):
    store notrap aligned v1, v0+32
    v2 = iconst.i64 0
    return v2
}}
"
    )
}

#[sapling::seed(parameters)]
fn a_store_into_a_taken_parameters_block_is_accepted() -> Result<(), String> {
    crate::accepted(&first_element_stored(""))
}

#[sapling::breaks(a_store_into_a_taken_parameters_block_is_accepted)]
fn a_store_into_a_lent_parameters_block() -> Result<(), String> {
    crate::accepted(&first_element_stored(", lent"))
}
