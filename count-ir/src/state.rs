use cranelift_codegen::FxHashMap;
use cranelift_codegen::ir::pcc::{ArrayLayout, Fact};
use cranelift_codegen::ir::{Function, InstructionData, MemoryType, Opcode, StackSlot, Value, ValueDef};

use crate::differences::{Differences, Node};

pub const NEARBY: usize = 256;
pub const EXACT_FLOAT: i64 = 1 << 53;
pub const PARTNERS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub index: Option<Node>,
    pub scale: i64,
    pub k: i64,
}

impl Place {
    pub fn at(k: i64) -> Place {
        Place { index: None, scale: 1, k }
    }

    pub fn moved(self, k: i64) -> Option<Place> {
        Some(Place { k: self.k.checked_add(k)?, ..self })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Points {
    Array { instance: u32, low: Place, high: Place, nullable: bool },
    Mem { ty: MemoryType, low: i64, high: i64, nullable: bool },
    Slot { slot: StackSlot, low: i64, high: i64 },
}

impl Points {
    pub fn nullable(&self) -> bool {
        match self {
            Points::Array { nullable, .. } | Points::Mem { nullable, .. } => *nullable,
            Points::Slot { .. } => false,
        }
    }

    pub fn not_null(self) -> Points {
        match self {
            Points::Array { instance, low, high, .. } => Points::Array { instance, low, high, nullable: false },
            Points::Mem { ty, low, high, .. } => Points::Mem { ty, low, high, nullable: false },
            slot => slot,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Instance {
    pub layout: ArrayLayout,
    pub root: Value,
    pub frame: Option<StackSlot>,
    pub next: Option<u32>,
    pub lent: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Stored {
    pub slot: StackSlot,
    pub offset: i64,
    pub size: i64,
    pub value: Option<i64>,
}

#[derive(Clone, Copy)]
pub struct Mark {
    pub bounds: usize,
    points: usize,
    instances: usize,
    exact: usize,
    whole: usize,
    sums: usize,
    products: usize,
    unequal: usize,
    virtuals: usize,
    stored: usize,
    float_constants: usize,
    conversions: usize,
    truncations: usize,
    regenerated: usize,
    masks: usize,
    defined: usize,
    adds: usize,
    no_overflow: usize,
    deferred: usize,
    certified: usize,
    repeated: usize,
    twins: usize,
    compared: usize,
}

pub struct State<'f> {
    pub func: &'f Function,
    pub differences: Differences,
    points: Vec<Option<Points>>,
    points_log: Vec<(Value, Option<Points>)>,
    pub instances: Vec<Instance>,
    exact: Vec<bool>,
    exact_log: Vec<Value>,
    whole: Vec<bool>,
    whole_log: Vec<Value>,
    pub sums: Vec<(Value, Node, Node, bool)>,
    pub products: Vec<(Value, Value, Value)>,
    pub unequal: Vec<(Node, i64)>,
    virtuals: Vec<(Node, Node)>,
    virtual_index: FxHashMap<(Node, Node), u32>,
    pub stored: Vec<Stored>,
    float_constants: Vec<u64>,
    pub conversions: Vec<(Value, Value)>,
    pub truncations: Vec<(Value, Value)>,
    regenerated: Vec<u32>,
    pub masks: Vec<(Value, Value, i64)>,
    pub adds: Vec<Value>,
    pub no_overflow: Vec<Value>,
    pub deferred: Vec<crate::condition::Atom>,
    pub certified: Vec<Value>,
    pub repeated: Vec<(Opcode, Value, Value, Value)>,
    pub twins: Vec<(Value, Value)>,
    pub compared: Vec<Node>,
    defined: Vec<bool>,
    defined_log: Vec<Value>,
}

impl<'f> State<'f> {
    pub fn new(func: &'f Function) -> Self {
        let values = func.dfg.num_values();
        State {
            func,
            differences: Differences::default(),
            points: vec![None; values],
            points_log: Vec::new(),
            instances: Vec::new(),
            exact: vec![false; values],
            exact_log: Vec::new(),
            whole: vec![false; values],
            whole_log: Vec::new(),
            sums: Vec::new(),
            products: Vec::new(),
            unequal: Vec::new(),
            virtuals: Vec::new(),
            virtual_index: FxHashMap::default(),
            stored: Vec::new(),
            float_constants: Vec::new(),
            conversions: Vec::new(),
            truncations: Vec::new(),
            regenerated: Vec::new(),
            masks: Vec::new(),
            adds: Vec::new(),
            no_overflow: Vec::new(),
            deferred: Vec::new(),
            certified: Vec::new(),
            repeated: Vec::new(),
            twins: Vec::new(),
            compared: Vec::new(),
            defined: vec![false; values],
            defined_log: Vec::new(),
        }
    }

    pub fn mark(&self) -> Mark {
        Mark {
            bounds: self.differences.mark(),
            points: self.points_log.len(),
            instances: self.instances.len(),
            exact: self.exact_log.len(),
            whole: self.whole_log.len(),
            sums: self.sums.len(),
            products: self.products.len(),
            unequal: self.unequal.len(),
            virtuals: self.virtuals.len(),
            stored: self.stored.len(),
            float_constants: self.float_constants.len(),
            conversions: self.conversions.len(),
            truncations: self.truncations.len(),
            regenerated: self.regenerated.len(),
            masks: self.masks.len(),
            defined: self.defined_log.len(),
            adds: self.adds.len(),
            no_overflow: self.no_overflow.len(),
            deferred: self.deferred.len(),
            certified: self.certified.len(),
            repeated: self.repeated.len(),
            twins: self.twins.len(),
            compared: self.compared.len(),
        }
    }

    pub fn restore(&mut self, mark: Mark) {
        self.masks.truncate(mark.masks);
        self.adds.truncate(mark.adds);
        self.no_overflow.truncate(mark.no_overflow);
        self.deferred.truncate(mark.deferred);
        self.certified.truncate(mark.certified);
        self.repeated.truncate(mark.repeated);
        self.twins.truncate(mark.twins);
        self.compared.truncate(mark.compared);
        while self.defined_log.len() > mark.defined {
            let value = self.defined_log.pop().expect("a definition is logged past the mark");
            self.defined[value.as_u32() as usize] = false;
        }
        while self.regenerated.len() > mark.regenerated {
            let old = self.regenerated.pop().expect("a regeneration is logged past the mark");
            self.instances[old as usize].next = None;
        }
        self.differences.restore(mark.bounds);
        while self.points_log.len() > mark.points {
            let (value, before) = self.points_log.pop().expect("a pointer fact is logged past the mark");
            self.points[value.as_u32() as usize] = before;
        }
        self.instances.truncate(mark.instances);
        while self.exact_log.len() > mark.exact {
            let value = self.exact_log.pop().expect("an exact value is logged past the mark");
            self.exact[value.as_u32() as usize] = false;
        }
        while self.whole_log.len() > mark.whole {
            let value = self.whole_log.pop().expect("a whole value is logged past the mark");
            self.whole[value.as_u32() as usize] = false;
        }
        self.sums.truncate(mark.sums);
        self.products.truncate(mark.products);
        self.unequal.truncate(mark.unequal);
        while self.virtuals.len() > mark.virtuals {
            let pair = self.virtuals.pop().expect("a sum node is logged past the mark");
            self.virtual_index.remove(&pair);
        }
        self.stored.truncate(mark.stored);
        self.float_constants.truncate(mark.float_constants);
        self.conversions.truncate(mark.conversions);
        self.truncations.truncate(mark.truncations);
    }

    pub fn consistent(&self) -> bool {
        self.differences.consistent()
    }

    pub fn points(&self, value: Value) -> Option<&Points> {
        self.points[self.func.dfg.resolve_aliases(value).as_u32() as usize].as_ref()
    }

    pub fn set_points(&mut self, value: Value, points: Option<Points>) {
        let at = value.as_u32() as usize;
        let before = std::mem::replace(&mut self.points[at], points);
        self.points_log.push((value, before));
    }

    pub fn start_instance(&mut self, layout: ArrayLayout, root: Value) -> u32 {
        self.started(layout, root, None)
    }

    pub fn start_frame(&mut self, layout: ArrayLayout, root: Value, slot: StackSlot) -> u32 {
        self.started(layout, root, Some(slot))
    }

    fn started(&mut self, layout: ArrayLayout, root: Value, frame: Option<StackSlot>) -> u32 {
        let instance = self.instances.len() as u32;
        let (length, capacity) = (Node::Length(instance), Node::Capacity(instance));
        let longest = layout.longest.min(i64::MAX as u64) as i64;
        self.bound(Node::Zero, length, -(layout.shortest.min(i64::MAX as u64) as i64));
        self.bound(length, Node::Zero, longest);
        if layout.capacity_offset.is_some() {
            self.bound(length, capacity, 0);
            self.bound(capacity, Node::Zero, longest);
        }
        self.instances.push(Instance { layout, root, frame, next: None, lent: false });
        instance
    }

    pub fn current(&self, instance: u32) -> u32 {
        let mut at = instance;
        while let Some(next) = self.instances[at as usize].next {
            at = next;
        }
        at
    }

    pub fn regenerate(&mut self, instance: u32, length: Node) {
        let old = self.current(instance);
        let Instance { layout, root, frame, lent, .. } = self.instances[old as usize].clone();
        let new = self.started(layout, root, frame);
        self.instances[new as usize].lent = lent;
        self.equate(Node::Capacity(new), Node::Capacity(old), 0);
        self.equate(Node::Length(new), length, 0);
        self.instances[old as usize].next = Some(new);
        self.regenerated.push(old);
    }

    pub fn lent(&self, instance: u32) -> bool {
        self.instances[self.current(instance) as usize].lent
    }

    pub fn layout(&self, instance: u32) -> &ArrayLayout {
        &self.instances[self.current(instance) as usize].layout
    }

    pub fn bound(&mut self, x: Node, y: Node, c: i64) {
        self.differences.bound(x, y, c);
    }

    pub fn equate(&mut self, x: Node, y: Node, k: i64) {
        self.bound(x, y, k);
        if let Some(back) = k.checked_neg() {
            self.bound(y, x, back);
        }
    }

    pub fn holds(&self, x: Node, y: Node, c: i64) -> bool {
        self.differences.holds(x, y, c)
    }

    pub fn tightest(&self, x: Node, y: Node) -> Option<i64> {
        self.differences.tightest(x, y)
    }

    pub fn most(&self, node: Node) -> Option<i64> {
        self.differences.tightest_within(node, Node::Zero, NEARBY * 4)
    }

    pub fn least(&self, node: Node) -> Option<i64> {
        self.differences.tightest_within(Node::Zero, node, NEARBY * 4).and_then(i64::checked_neg)
    }

    pub fn holds_near(&self, x: Node, y: Node, c: i64) -> bool {
        self.differences.holds_within(x, y, c, NEARBY)
    }

    pub fn constant(&self, value: Value) -> Option<i64> {
        let value = self.func.dfg.resolve_aliases(value);
        if let ValueDef::Result(inst, 0) = self.func.dfg.value_def(value)
            && let InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } = self.func.dfg.insts[inst]
        {
            let bits = self.func.dfg.value_type(value).bits();
            let raw = imm.bits();
            return Some(match bits {
                64 => raw,
                bits => (raw << (64 - bits)) >> (64 - bits),
            });
        }
        let (most, least) = (self.most(Node::Value(value.as_u32()))?, self.least(Node::Value(value.as_u32()))?);
        (most == least).then_some(most)
    }

    pub fn set_exact(&mut self, value: Value) {
        let at = value.as_u32() as usize;
        if !self.exact[at] {
            self.exact[at] = true;
            self.exact_log.push(value);
        }
    }

    pub fn exact(&self, value: Value) -> bool {
        self.exact[self.func.dfg.resolve_aliases(value).as_u32() as usize]
    }

    pub fn set_whole(&mut self, value: Value) {
        let at = value.as_u32() as usize;
        if !self.whole[at] {
            self.whole[at] = true;
            self.whole_log.push(value);
        }
    }

    pub fn whole(&self, value: Value) -> bool {
        self.whole[self.func.dfg.resolve_aliases(value).as_u32() as usize]
    }

    pub fn virtual_count(&self) -> usize {
        self.virtuals.len()
    }

    pub fn has_sum(&self, a: Node, b: Node) -> bool {
        let pair = if a <= b { (a, b) } else { (b, a) };
        self.virtual_index.contains_key(&pair)
    }

    pub fn sum_node(&mut self, a: Node, b: Node) -> Node {
        let pair = if a <= b { (a, b) } else { (b, a) };
        if let Some(&id) = self.virtual_index.get(&pair) {
            return Node::Sum(id);
        }
        let id = self.virtuals.len() as u32;
        self.virtuals.push(pair);
        self.virtual_index.insert(pair, id);
        let node = Node::Sum(id);
        self.exact_sum(node, a, b, false);
        node
    }

    pub fn sum_parts(&self, id: u32) -> (Node, Node) {
        self.virtuals[id as usize]
    }

    pub fn refresh_sum(&mut self, sum: Node) {
        if let Node::Sum(id) = sum {
            let (a, b) = self.virtuals[id as usize];
            self.exact_sum(sum, a, b, false);
        }
    }

    pub fn exact_sum(&mut self, out: Node, a: Node, b: Node, subtracted: bool) {
        if subtracted {
            if let Some(least) = self.least(b) {
                self.bound(out, a, least.checked_neg().unwrap_or(i64::MAX));
            }
            if let Some(most) = self.most(b) {
                self.bound(a, out, most);
            }
            if let (Some(most), Some(least)) = (self.most(a), self.least(b))
                && let Some(c) = most.checked_sub(least)
            {
                self.bound(out, Node::Zero, c);
            }
            if let (Some(least), Some(most)) = (self.least(a), self.most(b))
                && let Some(c) = least.checked_sub(most).and_then(i64::checked_neg)
            {
                self.bound(Node::Zero, out, c);
            }
            if let Some(gap) = self.differences.tightest_within(b, a, NEARBY) {
                self.bound(Node::Zero, out, gap);
            }
            if let Some(gap) = self.differences.tightest_within(a, b, NEARBY) {
                self.bound(out, Node::Zero, gap);
            }
            return;
        }
        for (one, other) in [(a, b), (b, a)] {
            if let Some(most) = self.most(other) {
                self.bound(out, one, most);
            }
            if let Some(least) = self.least(other).and_then(i64::checked_neg) {
                self.bound(one, out, least);
            }
        }
        let others: Vec<(Node, Node, Node)> = self
            .sums
            .iter()
            .filter(|&&(_, _, _, subtracted)| !subtracted)
            .map(|&(value, x, y, _)| (Node::Value(value.as_u32()), x, y))
            .chain(self.virtuals.iter().enumerate().map(|(id, &(x, y))| (Node::Sum(id as u32), x, y)))
            .filter(|&(node, x, y)| node != out && [x, y].iter().any(|&n| n == a || n == b))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .take(PARTNERS)
            .collect();
        for (node, x, y) in others {
            for (shared, mine) in [(a, b), (b, a)] {
                let theirs = if x == shared {
                    y
                } else if y == shared {
                    x
                } else {
                    continue;
                };
                if let Some(c) = self.differences.tightest_within(mine, theirs, NEARBY / 2) {
                    self.bound(out, node, c);
                }
                if let Some(c) = self.differences.tightest_within(theirs, mine, NEARBY / 2) {
                    self.bound(node, out, c);
                }
            }
        }
    }

    pub fn float_constant(&mut self, bits: u64) -> Node {
        let value = f64::from_bits(bits);
        let node = Node::FloatConst(bits);
        if value.is_nan() || self.float_constants.contains(&bits) {
            return node;
        }
        let below = self.float_constants.iter().copied().filter(|&o| f64::from_bits(o) <= value).max_by(|a, b| f64::from_bits(*a).total_cmp(&f64::from_bits(*b)));
        let above = self.float_constants.iter().copied().filter(|&o| f64::from_bits(o) >= value).min_by(|a, b| f64::from_bits(*a).total_cmp(&f64::from_bits(*b)));
        for (other, lower) in [(below, true), (above, false)] {
            let Some(other) = other else { continue };
            let that = f64::from_bits(other);
            if that == value {
                self.equate(node, Node::FloatConst(other), 0);
            } else if lower {
                self.bound(Node::FloatConst(other), node, -1);
            } else {
                self.bound(node, Node::FloatConst(other), -1);
            }
        }
        self.float_constants.push(bits);
        node
    }

    pub fn float_constants(&self) -> &[u64] {
        &self.float_constants
    }

    pub fn define(&mut self, value: Value) {
        let at = value.as_u32() as usize;
        if !self.defined[at] {
            self.defined[at] = true;
            self.defined_log.push(value);
        }
    }

    pub fn defined(&self, value: u32) -> bool {
        self.defined[value as usize]
    }

    pub fn stated_fact(&self, value: Value) -> Option<&Fact> {
        self.func.dfg.facts.get(value).and_then(|fact| fact.as_ref())
    }
}
