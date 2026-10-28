//! Proof-carrying code: contracts on signatures and fields, checked over the final VCode.

use crate::ir;
use crate::ir::types::*;
use crate::isa::TargetIsa;
use crate::machinst::{BlockIndex, LowerBackend, MachInst, VCode};
use crate::trace;
use core::fmt;
use crate::ir::condcodes::CondCode;
use alloc::vec;
use alloc::vec::Vec;
use regalloc2::Function as _;
use regalloc2::VReg;

#[cfg(feature = "enable-serde")]
use serde_derive::{Deserialize, Serialize};

/// What a check answers.
pub type PccResult<T> = core::result::Result<T, PccError>;

/// Why a check refused.
#[derive(Debug, Clone)]
pub enum PccError {
    /// An operation wraps around.
    Overflow,
    /// An operand needs a fact and has none.
    MissingFact,
    /// A fact is not derivable here.
    UnsupportedFact,
    /// A block parameter's fact fails on an edge.
    UnsupportedBlockparam,
    /// A memory access is out of bounds.
    OutOfBounds,
    /// The backend has no checker.
    UnimplementedBackend,
    /// The instruction has no check.
    UnimplementedInst,
    /// No field at that offset.
    InvalidFieldOffset,
    /// A field accessed with another type.
    BadFieldType,
    /// A store into a read-only field.
    WriteToReadOnlyField,
    /// A store that does not meet its field's fact.
    InvalidStoredFact,
    /// A call or return operand misses its contract.
    ContractUnmet,
    /// A length stored past the capacity, or with no capacity to hold it to.
    LengthBeyondCapacity,
}

/// How an array is laid out in memory.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[cfg_attr(feature = "enable-serde", derive(Serialize, Deserialize))]
pub struct ArrayLayout {
    /// Bytes before the payload.
    pub header: u64,
    /// Bytes per element.
    pub stride: u32,
    /// Where the header holds the length.
    pub length_offset: u64,
    /// Where the header holds the capacity, when it holds one.
    pub capacity_offset: Option<u64>,
    /// The largest length ever allocated.
    pub longest: u64,
    /// The least length ever held.
    pub shortest: u64,
    /// What each element is.
    pub elements: Elements,
}

/// What an array's elements are.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[cfg_attr(feature = "enable-serde", derive(Serialize, Deserialize))]
pub enum Elements {
    /// Plain values.
    Values,
    /// Pointers to arrays laid out like the array holding them.
    Itself,
    /// Pointers to arrays of this layout.
    Arrays(alloc::boxed::Box<ArrayLayout>),
}

impl ArrayLayout {
    fn valid(&self) -> bool {
        let payload = i128::from(self.longest) * i128::from(self.stride) + i128::from(self.header);
        let nested = match &self.elements {
            Elements::Values | Elements::Itself => true,
            Elements::Arrays(layout) => layout.valid(),
        };
        self.stride > 0
            && self.length_offset + 8 <= self.header
            && self.capacity_offset.is_none_or(|at| at + 8 <= self.header && at != self.length_offset)
            && payload <= i128::from(i64::MAX)
            && self.shortest <= self.longest
            && nested
    }

    /// Whether every array laid out so is also laid out as `owed`.
    pub fn fits(&self, owed: &ArrayLayout) -> bool {
        self.header == owed.header
            && self.stride == owed.stride
            && self.length_offset == owed.length_offset
            && self.capacity_offset == owed.capacity_offset
            && self.longest <= owed.longest
            && self.shortest >= owed.shortest
            && self.elements == owed.elements
    }

    /// The layout of the arrays the elements point to.
    pub fn element(&self) -> Option<ArrayLayout> {
        match &self.elements {
            Elements::Values => None,
            Elements::Itself => Some(self.clone()),
            Elements::Arrays(layout) => Some((**layout).clone()),
        }
    }
}

impl fmt::Display for ArrayLayout {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} + {} * len at {}", self.header, self.stride, self.length_offset)?;
        if let Some(capacity_offset) = self.capacity_offset {
            write!(f, " cap at {capacity_offset}")?;
        }
        if self.shortest > 0 {
            write!(f, " from {}", self.shortest)?;
        }
        write!(f, " up to {:#x}", self.longest)?;
        match &self.elements {
            Elements::Values => Ok(()),
            Elements::Itself => write!(f, " of itself"),
            Elements::Arrays(layout) => write!(f, " of ({layout})"),
        }
    }
}

/// Where a returned array's length comes from.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
#[cfg_attr(feature = "enable-serde", derive(Serialize, Deserialize))]
pub enum Counted {
    /// The length is the value of this parameter.
    Argument(u8),
    /// The length is that of the array this parameter points to.
    ArrayAt(u8),
    /// The length is that of the array this parameter points to, and the capacity exceeds it.
    Grown(u8),
}

/// A fact on a value or a register.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[cfg_attr(feature = "enable-serde", derive(Serialize, Deserialize))]
pub enum Fact {
    /// Bits within an unsigned range.
    Range {
        /// Bits counted from the lowest.
        bit_width: u16,
        /// The least value.
        min: u64,
        /// The greatest value.
        max: u64,
    },

    /// A signed value between two register bounds.
    DynamicRange {
        /// Always 64.
        bit_width: u16,
        /// The lower bound.
        min: Expr,
        /// The upper bound.
        max: Expr,
    },

    /// A pointer into a memory type.
    Mem {
        /// The memory type.
        ty: ir::MemoryType,
        /// The least offset.
        min_offset: u64,
        /// The greatest offset.
        max_offset: u64,
        /// May also be null.
        nullable: bool,
    },

    /// A contract: so many bytes past a live array's header.
    ArrayPointer {
        /// The array's layout.
        layout: ArrayLayout,
        /// Bytes past the header.
        offset: i64,
        /// May also be null.
        nullable: bool,
        /// Where the signature says the array's length comes from.
        counted: Option<Counted>,
    },

    /// A pointer into one array instance, derived by the checker.
    InArray {
        /// The instance's index.
        instance: u32,
        /// The lower bound.
        min: Expr,
        /// The upper bound.
        max: Expr,
        /// May also be null.
        nullable: bool,
    },

    /// Two facts that cannot both hold.
    Conflict,
}

/// `scale * base + offset`, with `base` a register.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
#[cfg_attr(feature = "enable-serde", derive(Serialize, Deserialize))]
pub struct Expr {
    /// The register, if any.
    pub base: Option<u32>,
    /// The multiplier.
    pub scale: u32,
    /// The constant added.
    pub offset: i64,
}

impl Expr {
    /// A constant.
    pub fn constant(offset: i64) -> Self {
        Expr {
            base: None,
            scale: 1,
            offset,
        }
    }

    /// This plus a constant.
    pub fn offset(&self, offset: i64) -> Option<Expr> {
        Some(Expr {
            base: self.base,
            scale: self.scale,
            offset: self.offset.checked_add(offset)?,
        })
    }

    fn le(lhs: &Expr, rhs: &Expr) -> bool {
        Expr::comparable(lhs, rhs) && lhs.offset <= rhs.offset
    }

    fn comparable(lhs: &Expr, rhs: &Expr) -> bool {
        lhs.base == rhs.base && (lhs.base.is_none() || lhs.scale == rhs.scale)
    }

    fn larger(lhs: &Expr, rhs: &Expr) -> Expr {
        if lhs.offset >= rhs.offset { *lhs } else { *rhs }
    }

    fn smaller(lhs: &Expr, rhs: &Expr) -> Expr {
        if lhs.offset <= rhs.offset { *lhs } else { *rhs }
    }

    fn as_constant(&self) -> Option<i64> {
        self.base.is_none().then_some(self.offset)
    }
}

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Some(base) = self.base else {
            return match self.offset {
                offset if offset < 0 => write!(f, "-{:#x}", -i128::from(offset)),
                offset => write!(f, "{offset:#x}"),
            };
        };
        if self.scale != 1 {
            write!(f, "{}*", self.scale)?;
        }
        write!(f, "v{base}")?;
        match self.offset {
            0 => Ok(()),
            offset if offset < 0 => write!(f, "-{:#x}", -i128::from(offset)),
            offset => write!(f, "+{offset:#x}"),
        }
    }
}

impl fmt::Display for Fact {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let nullable_flag = |nullable: bool| if nullable { ", nullable" } else { "" };
        match self {
            Fact::Range {
                bit_width,
                min,
                max,
            } => write!(f, "range({bit_width}, {min:#x}, {max:#x})"),
            Fact::DynamicRange {
                bit_width,
                min,
                max,
            } => {
                write!(f, "dynamic_range({bit_width}, {min}, {max})")
            }
            Fact::Mem {
                ty,
                min_offset,
                max_offset,
                nullable,
            } => {
                write!(f, "mem({ty}, {min_offset:#x}, {max_offset:#x}{})", nullable_flag(*nullable))
            }
            Fact::ArrayPointer { layout, offset, nullable, counted } => {
                write!(f, "array_pointer({layout}, {offset}{}", nullable_flag(*nullable))?;
                match counted {
                    Some(Counted::Argument(argument)) => write!(f, ", counted {argument})"),
                    Some(Counted::ArrayAt(argument)) => write!(f, ", counted like {argument})"),
                    Some(Counted::Grown(argument)) => write!(f, ", counted like {argument} with room)"),
                    None => write!(f, ")"),
                }
            }
            Fact::InArray {
                instance,
                min,
                max,
                nullable,
            } => {
                write!(f, "in_array(a{instance}, {min}, {max}{})", nullable_flag(*nullable))
            }
            Fact::Conflict => write!(f, "conflict"),
        }
    }
}

impl Fact {
    /// One exact value.
    pub fn constant(bit_width: u16, value: u64) -> Self {
        debug_assert!(value <= max_value_for_width(bit_width));
        Fact::Range {
            bit_width,
            min: value,
            max: value,
        }
    }

    /// Every value of the width.
    pub const fn max_range_for_width(bit_width: u16) -> Self {
        match bit_width {
            bit_width if bit_width < 64 => Fact::Range {
                bit_width,
                min: 0,
                max: (1u64 << bit_width) - 1,
            },
            64 => Fact::Range {
                bit_width: 64,
                min: 0,
                max: u64::MAX,
            },
            _ => panic!("bit width too large!"),
        }
    }

    /// Every value of the narrow width, zero-extended.
    pub const fn max_range_for_width_extended(from_width: u16, to_width: u16) -> Self {
        debug_assert!(from_width <= to_width);
        match from_width {
            from_width if from_width < 64 => Fact::Range {
                bit_width: to_width,
                min: 0,
                max: (1u64 << from_width) - 1,
            },
            64 => Fact::Range {
                bit_width: to_width,
                min: 0,
                max: u64::MAX,
            },
            _ => panic!("bit width too large!"),
        }
    }

    /// The widest fact a type allows.
    pub fn infer_from_type(ty: ir::Type) -> Option<&'static Self> {
        static FACTS: [Fact; 4] = [
            Fact::max_range_for_width(8),
            Fact::max_range_for_width(16),
            Fact::max_range_for_width(32),
            Fact::max_range_for_width(64),
        ];
        match ty {
            I8 => Some(&FACTS[0]),
            I16 => Some(&FACTS[1]),
            I32 => Some(&FACTS[2]),
            I64 => Some(&FACTS[3]),
            _ => None,
        }
    }

    /// Whether instructions carry it forward unasked.
    pub fn propagates(&self) -> bool {
        match self {
            Fact::Mem { .. } | Fact::ArrayPointer { .. } | Fact::InArray { .. } => true,
            Fact::DynamicRange { min, max, .. } => min.base.is_none() && max.base.is_none(),
            _ => false,
        }
    }

    /// Whether the CLIF may state it.
    pub fn is_statable(&self) -> bool {
        match self {
            Fact::Range { .. } | Fact::Mem { .. } | Fact::ArrayPointer { .. } | Fact::Conflict => true,
            Fact::DynamicRange { min, max, .. } => min.base.is_none() && max.base.is_none(),
            _ => false,
        }
    }

    /// The one value, if exactly one.
    pub fn as_const(&self, bits: u16) -> Option<u64> {
        match self {
            Fact::Range {
                bit_width,
                min,
                max,
            } if *bit_width == bits && min == max => Some(*min),
            _ => None,
        }
    }

    /// Both facts at once.
    pub fn intersect(a: &Fact, b: &Fact) -> Fact {
        match (a, b) {
            (
                Fact::Range {
                    bit_width: bw_lhs,
                    min: min_lhs,
                    max: max_lhs,
                },
                Fact::Range {
                    bit_width: bw_rhs,
                    min: min_rhs,
                    max: max_rhs,
                },
            ) if bw_lhs == bw_rhs && max_lhs >= min_rhs && max_rhs >= min_lhs => Fact::Range {
                bit_width: *bw_lhs,
                min: core::cmp::max(*min_lhs, *min_rhs),
                max: core::cmp::min(*max_lhs, *max_rhs),
            },

            (
                Fact::DynamicRange {
                    bit_width: bw_lhs,
                    min: min_lhs,
                    max: max_lhs,
                },
                Fact::DynamicRange {
                    bit_width: bw_rhs,
                    min: min_rhs,
                    max: max_rhs,
                },
            ) if bw_lhs == bw_rhs
                && Expr::comparable(min_lhs, min_rhs)
                && Expr::comparable(max_lhs, max_rhs) =>
            {
                Fact::DynamicRange {
                    bit_width: *bw_lhs,
                    min: Expr::larger(min_lhs, min_rhs),
                    max: Expr::smaller(max_lhs, max_rhs),
                }
            }

            (
                Fact::Mem {
                    ty: ty_lhs,
                    min_offset: min_offset_lhs,
                    max_offset: max_offset_lhs,
                    nullable: nullable_lhs,
                },
                Fact::Mem {
                    ty: ty_rhs,
                    min_offset: min_offset_rhs,
                    max_offset: max_offset_rhs,
                    nullable: nullable_rhs,
                },
            ) if ty_lhs == ty_rhs
                && max_offset_lhs >= min_offset_rhs
                && max_offset_rhs >= min_offset_lhs =>
            {
                Fact::Mem {
                    ty: *ty_lhs,
                    min_offset: core::cmp::max(*min_offset_lhs, *min_offset_rhs),
                    max_offset: core::cmp::min(*max_offset_lhs, *max_offset_rhs),
                    nullable: *nullable_lhs && *nullable_rhs,
                }
            }

            (
                Fact::InArray {
                    instance: instance_lhs,
                    min: min_lhs,
                    max: max_lhs,
                    nullable: null_lhs,
                },
                Fact::InArray {
                    instance: instance_rhs,
                    min: min_rhs,
                    max: max_rhs,
                    nullable: null_rhs,
                },
            ) if instance_lhs == instance_rhs
                && Expr::comparable(min_lhs, min_rhs)
                && Expr::comparable(max_lhs, max_rhs) =>
            {
                Fact::InArray {
                    instance: *instance_lhs,
                    min: Expr::larger(min_lhs, min_rhs),
                    max: Expr::smaller(max_lhs, max_rhs),
                    nullable: *null_lhs && *null_rhs,
                }
            }

            (
                Fact::ArrayPointer {
                    layout: layout_lhs,
                    offset: offset_lhs,
                    nullable: null_lhs,
                    counted: counted_lhs,
                },
                Fact::ArrayPointer {
                    layout: layout_rhs,
                    offset: offset_rhs,
                    nullable: null_rhs,
                    counted: counted_rhs,
                },
            ) if layout_lhs == layout_rhs && offset_lhs == offset_rhs => Fact::ArrayPointer {
                layout: layout_lhs.clone(),
                offset: *offset_lhs,
                nullable: *null_lhs && *null_rhs,
                counted: counted_lhs.filter(|argument| counted_rhs == &Some(*argument)),
            },

            _ => Fact::Conflict,
        }
    }
}

macro_rules! ensure {
    ( $condition:expr, $err:tt $(,)? ) => {
        if !$condition {
            return Err(PccError::$err);
        }
    };
}

macro_rules! bail {
    ( $err:tt ) => {{
        return Err(PccError::$err);
    }};
}

/// A term of the difference constraints.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Node {
    /// The constant zero.
    Zero,
    /// A register.
    Reg(u32),
    /// An array instance's length.
    Length(u32),
    /// The length of the array instance a register roots.
    LengthOf(u32),
    /// An array instance's capacity.
    Capacity(u32),
    /// The capacity of the array instance a register roots.
    CapacityOf(u32),
    /// A floating-point register, ordered against others and against constants.
    Float(u32),
    /// A floating-point constant, by its bits.
    FloatConst(u64),
    /// The whole product a multiply computes, named by the register it writes.
    Product(u32),
}

/// Constraints `x - y <= c` on signed 64-bit nodes.
#[derive(Clone, Debug, Default)]
pub struct Differences {
    bounds: Vec<(Node, Node, i64)>,
    index: crate::FxHashMap<Node, usize>,
    nodes: Vec<Node>,
    forward: Vec<Vec<(usize, i128)>>,
    backward: Vec<Vec<(usize, i128)>>,
    potential: Vec<i128>,
    broken: Option<usize>,
}

impl Differences {
    /// How many are stated.
    pub fn mark(&self) -> usize {
        self.bounds.len()
    }

    /// Drops those stated since the mark.
    pub fn restore(&mut self, mark: usize) {
        while self.bounds.len() > mark {
            let (x, y, _) = self.bounds.pop().expect("a bound is stated past the mark");
            self.forward[self.index[&y]].pop();
            self.backward[self.index[&x]].pop();
        }
        if self.broken.is_some_and(|at| at >= mark) {
            self.broken = None;
        }
    }

    /// States `x - y <= c`.
    pub fn bound(&mut self, x: Node, y: Node, c: i64) {
        let (to, from) = (self.node(x), self.node(y));
        if self.forward[from].iter().any(|&(next, weight)| next == to && weight <= i128::from(c)) {
            return;
        }
        self.bounds.push((x, y, c));
        self.forward[from].push((to, i128::from(c)));
        self.backward[to].push((from, i128::from(c)));
        let lowered = self.potential[from] + i128::from(c);
        if self.broken.is_none() && lowered < self.potential[to] && !self.lower(to, lowered, from) {
            self.broken = Some(self.bounds.len() - 1);
        }
    }

    fn node(&mut self, node: Node) -> usize {
        if let Some(&at) = self.index.get(&node) {
            return at;
        }
        let at = self.nodes.len();
        self.index.insert(node, at);
        self.nodes.push(node);
        self.forward.push(Vec::new());
        self.backward.push(Vec::new());
        self.potential.push(0);
        at
    }

    fn lower(&mut self, start: usize, start_potential: i128, source: usize) -> bool {
        let drop = start_potential - self.potential[start];
        let mut lifted: crate::FxHashMap<usize, i128> = Default::default();
        let mut settled: crate::FxHashSet<usize> = Default::default();
        let mut lowered: Vec<(usize, i128)> = Vec::new();
        let mut heap = alloc::collections::BinaryHeap::new();
        lifted.insert(start, 0);
        heap.push(core::cmp::Reverse((0i128, start)));
        while let Some(core::cmp::Reverse((reached, at))) = heap.pop() {
            if reached >= -drop {
                break;
            }
            if !settled.insert(at) {
                continue;
            }
            if at == source {
                return false;
            }
            lowered.push((at, self.potential[at] + reached + drop));
            for &(next, weight) in &self.forward[at] {
                let candidate = reached + weight + self.potential[at] - self.potential[next];
                if candidate < -drop && lifted.get(&next).is_none_or(|&known| candidate < known) {
                    lifted.insert(next, candidate);
                    heap.push(core::cmp::Reverse((candidate, next)));
                }
            }
        }
        for (node, potential) in lowered {
            self.potential[node] = potential;
        }
        true
    }

    fn travel(&self, from: usize, reversed: bool, until: Option<usize>, budget: usize) -> crate::FxHashMap<usize, i128> {
        let adjacency = if reversed { &self.backward } else { &self.forward };
        let mut distance: crate::FxHashMap<usize, i128> = Default::default();
        let mut heap = alloc::collections::BinaryHeap::new();
        let mut settled = 0usize;
        distance.insert(from, 0);
        heap.push(core::cmp::Reverse((0i128, from)));
        while let Some(core::cmp::Reverse((reached, at))) = heap.pop() {
            if distance.get(&at).is_some_and(|&known| reached > known) {
                continue;
            }
            if until == Some(at) {
                break;
            }
            settled += 1;
            if settled > budget {
                break;
            }
            for &(next, weight) in &adjacency[at] {
                let lifted = match reversed {
                    false => weight + self.potential[at] - self.potential[next],
                    true => weight + self.potential[next] - self.potential[at],
                };
                let candidate = reached + lifted;
                if distance.get(&next).is_none_or(|&known| candidate < known) {
                    distance.insert(next, candidate);
                    heap.push(core::cmp::Reverse((candidate, next)));
                }
            }
        }
        distance
    }

    fn grounded(&self, from: usize, reversed: bool, to: usize, lifted: i128) -> i128 {
        match reversed {
            false => lifted - self.potential[from] + self.potential[to],
            true => lifted + self.potential[from] - self.potential[to],
        }
    }

    /// Whether `x - y <= c` follows.
    pub fn holds(&self, x: Node, y: Node, c: i64) -> bool {
        self.holds_within(x, y, c, usize::MAX)
    }

    pub(crate) fn holds_within(&self, x: Node, y: Node, c: i64, budget: usize) -> bool {
        if self.broken.is_some() {
            return false;
        }
        if x == y {
            return c >= 0;
        }
        if let (Some(&to), Some(&from)) = (self.index.get(&x), self.index.get(&y))
            && self.forward[from].iter().any(|&(next, weight)| next == to && weight <= i128::from(c))
        {
            return true;
        }
        self.tightest_within(x, y, budget).is_some_and(|tightest| tightest <= c)
    }

    pub(crate) fn tightest(&self, x: Node, y: Node) -> Option<i64> {
        self.tightest_within(x, y, usize::MAX)
    }

    pub(crate) fn tightest_within(&self, x: Node, y: Node, budget: usize) -> Option<i64> {
        if self.broken.is_some() {
            return None;
        }
        match (self.index.get(&x), self.index.get(&y)) {
            (Some(&to), Some(&from)) => {
                let lifted = *self.travel(from, false, Some(to), budget).get(&to)?;
                Some(clamped(self.grounded(from, false, to, lifted)))
            }
            _ => (x == y).then_some(0),
        }
    }

    pub(crate) fn stated(&self, x: Node, y: Node, c: i64) -> bool {
        match (self.index.get(&x), self.index.get(&y)) {
            (Some(&to), Some(&from)) => self.forward[from].iter().any(|&(next, weight)| next == to && weight <= i128::from(c)),
            _ => false,
        }
    }

    pub(crate) fn consistent(&self) -> bool {
        self.broken.is_none()
    }

    pub(crate) fn adjacent(&self, start: Node, reversed: bool) -> Vec<(Node, i64)> {
        let Some(&from) = self.index.get(&start).filter(|_| self.broken.is_none()) else {
            return Vec::new();
        };
        let adjacency = if reversed { &self.backward } else { &self.forward };
        adjacency[from].iter().map(|&(next, weight)| (self.nodes[next], clamped(weight))).collect()
    }

    pub(crate) fn reach(&self, start: Node, reversed: bool, budget: usize) -> crate::FxHashMap<Node, i64> {
        let Some(&from) = self.index.get(&start).filter(|_| self.broken.is_none()) else {
            return Default::default();
        };
        self.travel(from, reversed, None, budget)
            .into_iter()
            .map(|(to, lifted)| (self.nodes[to], clamped(self.grounded(from, reversed, to, lifted))))
            .collect()
    }
}

fn widened(held: &Fact, offered: &Fact) -> Option<Fact> {
    let (
        Fact::ArrayPointer { layout: a, offset: offset_a, nullable: nullable_a, .. },
        Fact::ArrayPointer { layout: b, offset: offset_b, nullable: nullable_b, .. },
    ) = (held, offered)
    else {
        return None;
    };
    let alike = a.header == b.header
        && a.stride == b.stride
        && a.length_offset == b.length_offset
        && a.capacity_offset == b.capacity_offset
        && a.elements == b.elements;
    (alike && offset_a == offset_b).then(|| Fact::ArrayPointer {
        layout: ArrayLayout {
            header: a.header,
            stride: a.stride,
            length_offset: a.length_offset,
            capacity_offset: a.capacity_offset,
            longest: a.longest.max(b.longest),
            shortest: a.shortest.min(b.shortest),
            elements: a.elements.clone(),
        },
        offset: *offset_a,
        nullable: *nullable_a || *nullable_b,
        counted: None,
    })
}

fn clamped(d: i128) -> i64 {
    d.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operand {
    Reg(u32),
    Imm(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Condition {
    Compare {
        cc: ir::condcodes::IntCC,
        lhs: Operand,
        rhs: Operand,
    },
    Holds(u32),
    Fails(u32),
    Float { strict: bool, lhs: u32, rhs: u32 },
    FloatEqual(u32, u32),
    Fits(u32),
    Overflows(u32),
    Unknown,
}

impl Condition {
    pub(crate) fn negated(self) -> Condition {
        match self {
            Condition::Compare { cc, lhs, rhs } => Condition::Compare {
                cc: cc.complement(),
                lhs,
                rhs,
            },
            Condition::Holds(reg) => Condition::Fails(reg),
            Condition::Fails(reg) => Condition::Holds(reg),
            Condition::Fits(reg) => Condition::Overflows(reg),
            Condition::Overflows(reg) => Condition::Fits(reg),
            Condition::Float { .. } | Condition::FloatEqual(..) | Condition::Unknown => Condition::Unknown,
        }
    }
}

#[derive(Clone, Debug)]
struct Instance {
    layout: ArrayLayout,
    root: u32,
}

#[derive(Clone, Copy)]
struct Mark {
    bounds: usize,
    defined: usize,
    constants: usize,
    regenerated: usize,
    exact: usize,
    wholes: usize,
}

#[derive(Default)]
struct Scope {
    differences: Differences,
    defined: Vec<u32>,
    entered: crate::FxHashMap<usize, usize>,
    in_scope: Vec<bool>,
    instances: Vec<Instance>,
    rooted: crate::FxHashMap<u32, u32>,
    current: Vec<u32>,
    regenerated: Vec<(u32, u32)>,
    pending: crate::FxHashMap<u32, Vec<(u32, i64)>>,
    offsets: crate::FxHashMap<u32, (u32, i64)>,
    sums_of: crate::FxHashMap<Node, Vec<u32>>,
    products: crate::FxHashMap<u32, (u32, u32)>,
    products_of: crate::FxHashMap<u32, Vec<u32>>,
    highs: crate::FxHashMap<u32, (u32, u32)>,
    signs: crate::FxHashMap<u32, u32>,
    deriving: Vec<u32>,
    settling: Vec<Node>,
    exact: crate::FxHashSet<u32>,
    settled: Vec<u32>,
    selections: Vec<(Condition, u32, Node, Node, i64)>,
    branch: Option<(BlockIndex, BlockIndex, Condition)>,
    loaded_length: Option<(u32, u32, i64)>,
    loaded_capacity: Option<(u32, u32)>,
    promised: crate::FxHashMap<u32, (u32, Counted)>,
    compares: crate::FxHashMap<u32, Vec<Condition>>,
    scaled: crate::FxHashMap<u32, (u32, u32)>,
    sums: crate::FxHashMap<u32, (Node, Node, bool)>,
    float_of: crate::FxHashMap<u32, u32>,
    conversions: crate::FxHashMap<u32, u32>,
    shifts: crate::FxHashMap<u32, (Shift, u32, u8)>,
    masks: crate::FxHashMap<u32, (u32, u64)>,
    unsigned_highs: crate::FxHashMap<u32, (u32, u32)>,
    quotients: crate::FxHashMap<u32, (u32, u32, bool)>,
    float_values: crate::FxHashMap<u32, u64>,
    wholes: crate::FxHashSet<u32>,
    whole_log: Vec<u32>,
    float_constants: Vec<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Shift {
    Logical,
    Arithmetic,
}

/// The checker's state over one function.
pub struct FactContext<'a> {
    function: &'a ir::Function,
    pointer_width: u16,
    scope: core::cell::RefCell<Scope>,
}

type Bound = (Node, Node, i64);

const NEARBY: usize = 256;

#[derive(Default)]
struct Candidates {
    assumed: crate::FxHashMap<u32, Vec<Bound>>,
    rejected: crate::FxHashSet<(u32, Bound)>,
    wholes: crate::FxHashSet<u32>,
    rejected_wholes: crate::FxHashSet<u32>,
    constants: crate::FxHashMap<(u32, Node, Node), Vec<i64>>,
    facts: crate::FxHashMap<u32, Fact>,
    rejected_facts: crate::FxHashSet<u32>,
    moved: Vec<u32>,
    changed: bool,
}

const CONSTANTS_OFFERED: usize = 3;

impl Candidates {
    fn offer_fact(&mut self, param: u32, fact: Fact) {
        if self.rejected_facts.contains(&param) {
            return;
        }
        match self.facts.get(&param) {
            Some(held) if *held == fact => {}
            Some(held) => match widened(held, &fact) {
                Some(wider) if wider == *held => {}
                Some(wider) => {
                    self.facts.insert(param, wider);
                    self.moved.push(param);
                    self.changed = true;
                }
                None => self.reject_fact(param),
            },
            None => {
                self.facts.insert(param, fact);
                self.moved.push(param);
                self.changed = true;
            }
        }
    }

    fn reject_fact(&mut self, param: u32) {
        if self.facts.remove(&param).is_some() {
            self.moved.push(param);
            self.changed = true;
        }
        self.rejected_facts.insert(param);
    }

    fn fact(&self, param: u32) -> Option<Fact> {
        self.facts.get(&param).cloned()
    }

    fn offer(&mut self, param: u32, bound: Bound) {
        if self.rejected.contains(&(param, bound)) {
            return;
        }
        let (x, y, c) = bound;
        let offered = self.constants.entry((param, x, y)).or_default();
        if !offered.contains(&c) {
            if offered.len() >= CONSTANTS_OFFERED {
                return;
            }
            offered.push(c);
        }
        let held = self.assumed.entry(param).or_default();
        if !held.contains(&bound) {
            held.push(bound);
            self.moved.push(param);
            self.changed = true;
        }
    }

    fn reject(&mut self, param: u32, bound: Bound) {
        self.moved.push(param);
        if let Some(held) = self.assumed.get_mut(&param) {
            held.retain(|&b| b != bound);
        }
        self.rejected.insert((param, bound));
        self.changed = true;
    }

    fn assumed(&self, param: u32) -> Vec<Bound> {
        self.assumed.get(&param).cloned().unwrap_or_default()
    }

    fn offer_whole(&mut self, param: u32) {
        if self.rejected_wholes.contains(&param) || !self.wholes.insert(param) {
            return;
        }
        self.moved.push(param);
        self.changed = true;
    }

    fn reject_whole(&mut self, param: u32) {
        if self.wholes.remove(&param) {
            self.moved.push(param);
            self.changed = true;
        }
        self.rejected_wholes.insert(param);
    }

    fn whole(&self, param: u32) -> bool {
        self.wholes.contains(&param)
    }
}

fn whole_constant(bits: u64) -> Option<i64> {
    let value = f64::from_bits(bits);
    (value.is_finite() && value == value.trunc() && value.abs() < i64::MAX as f64).then(|| value as i64)
}

impl<'a> FactContext<'a> {
    /// A context with nothing in scope.
    pub fn new(function: &'a ir::Function, pointer_width: u16) -> Self {
        FactContext {
            function,
            pointer_width,
            scope: Default::default(),
        }
    }

    fn over_registers(function: &'a ir::Function, pointer_width: u16, registers: usize) -> Self {
        let context = FactContext::new(function, pointer_width);
        context.scope.borrow_mut().in_scope = vec![false; registers];
        context
    }

    fn known(&self, node: Node) -> bool {
        let scope = self.scope.borrow();
        let in_scope = |reg: u32| scope.in_scope.get(reg as usize).copied().unwrap_or(false);
        match node {
            Node::Zero | Node::FloatConst(_) => true,
            Node::Reg(reg) | Node::LengthOf(reg) | Node::CapacityOf(reg) | Node::Float(reg) => in_scope(reg),
            Node::Product(reg) => scope.products.get(&reg).is_some_and(|&(a, b)| in_scope(a) && in_scope(b)),
            Node::Length(instance) | Node::Capacity(instance) => scope.instances.get(instance as usize).is_some_and(|i| in_scope(i.root)),
        }
    }

    pub(crate) fn node(&self, reg: u32) -> Option<Node> {
        self.known(Node::Reg(reg)).then_some(Node::Reg(reg))
    }

    pub(crate) fn holds(&self, x: Node, y: Node, c: i64) -> bool {
        if !self.known(x) || !self.known(y) {
            return false;
        }
        if self.scope.borrow().differences.holds(x, y, c) {
            return true;
        }
        let derived = [x, y].into_iter().any(|node| self.derive(node));
        derived && self.scope.borrow().differences.holds(x, y, c)
    }

    fn holds_within(&self, x: Node, y: Node, c: i64, budget: usize) -> bool {
        if !self.known(x) || !self.known(y) {
            return false;
        }
        if self.scope.borrow().differences.holds_within(x, y, c, budget) {
            return true;
        }
        let derived = [x, y].into_iter().any(|node| self.derive(node));
        derived && self.scope.borrow().differences.holds_within(x, y, c, budget)
    }

    fn derive(&self, node: Node) -> bool {
        let Node::Reg(reg) = node else {
            return false;
        };
        let sum = {
            let scope = self.scope.borrow();
            match scope.sums.get(&reg) {
                Some(&(a, b, subtracted)) if !scope.exact.contains(&reg) => Some((a, b, subtracted)),
                _ => None,
            }
        };
        let Some((a, b, subtracted)) = sum else {
            return false;
        };
        if self.scope.borrow().deriving.contains(&reg) {
            return false;
        }
        self.scope.borrow_mut().deriving.push(reg);
        self.sum_bounds(reg, a, b, subtracted, false, false);
        self.scope.borrow_mut().deriving.pop();
        self.scope.borrow().exact.contains(&reg)
    }

    pub(crate) fn summed(&self, out: u32, a: Node, b: Node, subtracted: bool) {
        {
            let mut scope = self.scope.borrow_mut();
            scope.sums.insert(out, (a, b, subtracted));
            for operand in [a, b] {
                let known_by = scope.sums_of.entry(operand).or_default();
                if !known_by.contains(&out) {
                    known_by.push(out);
                }
            }
        }
        self.sum_bounds(out, a, b, subtracted, false, true);
        if let (true, Node::Reg(dividend), Node::Reg(rounded)) = (subtracted, a, b) {
            self.remainder_by_a_power_of_two(out, dividend, rounded);
        }
    }

    fn constant_of(&self, reg: u32) -> Option<i64> {
        let scope = self.scope.borrow();
        let high = scope.differences.tightest_within(Node::Reg(reg), Node::Zero, NEARBY)?;
        let low = scope.differences.tightest_within(Node::Zero, Node::Reg(reg), NEARBY)?;
        (high == low.checked_neg()?).then_some(high)
    }

    pub(crate) fn masked(&self, out: u32, input: u32, mask: u64) {
        self.scope.borrow_mut().masks.insert(out, (input, mask));
        let Ok(mask) = i64::try_from(mask) else { return };
        let x = Node::Reg(out);
        self.state(Node::Zero, x, 0);
        self.state(x, Node::Zero, mask);
        if self.holds(Node::Zero, Node::Reg(input), 0) {
            self.state(x, Node::Reg(input), 0);
        }
        self.settle(out);
    }

    pub(crate) fn shifted_right(&self, out: u32, input: u32, amount: u8, shift: Shift) {
        self.scope.borrow_mut().shifts.insert(out, (shift, input, amount));
        if amount == 0 || amount > 63 {
            return;
        }
        let (x, from) = (Node::Reg(out), Node::Reg(input));
        match shift {
            Shift::Logical => {
                let most = i64::try_from((1u128 << (64 - u32::from(amount))) - 1).unwrap_or(i64::MAX);
                self.state(Node::Zero, x, 0);
                self.state(x, Node::Zero, most);
                if self.holds(Node::Zero, from, 0) {
                    self.state(x, from, 0);
                }
            }
            Shift::Arithmetic => {
                let reach = 1i64 << (63 - u32::from(amount));
                self.state(Node::Zero, x, reach);
                self.state(x, Node::Zero, reach - 1);
                if self.holds(Node::Zero, from, 0) {
                    self.state(Node::Zero, x, 0);
                    self.state(x, from, 0);
                }
                if self.holds(from, Node::Zero, 0) {
                    self.state(x, Node::Zero, 0);
                    self.state(from, x, 0);
                }
            }
        }
        self.settle(out);
    }

    pub(crate) fn unsigned_high(&self, out: u32, a: u32, b: u32) {
        self.scope.borrow_mut().unsigned_highs.insert(out, (a, b));
    }

    pub(crate) fn divided(&self, out: u32, dividend: u32, divisor: u32, signed: bool) {
        self.scope.borrow_mut().quotients.insert(out, (dividend, divisor, signed));
    }

    pub(crate) fn subtracted_product(&self, out: u32, quotient: u32, divisor: u32, dividend: u32) {
        let Some(d) = self.constant_of(divisor).filter(|&d| d >= 2) else { return };
        let divided = self.scope.borrow().quotients.get(&quotient).copied();
        let unsigned = match divided {
            Some((x, by, signed)) => x == dividend && by == divisor && !signed,
            None => self.magic_unsigned_quotient(quotient, dividend, d as u64),
        };
        let signed = match divided {
            Some((x, by, signed)) => x == dividend && by == divisor && signed,
            None => !unsigned && self.magic_signed_quotient(quotient, dividend, d),
        };
        if unsigned || signed {
            self.remainder_bounds(out, dividend, d, unsigned);
        }
    }

    fn remainder_bounds(&self, out: u32, dividend: u32, d: i64, unsigned: bool) {
        let r = Node::Reg(out);
        self.state(r, Node::Zero, d - 1);
        if unsigned || self.holds(Node::Zero, Node::Reg(dividend), 0) {
            self.state(Node::Zero, r, 0);
        } else {
            self.state(Node::Zero, r, d - 1);
            if self.holds(Node::Reg(dividend), Node::Zero, 0) {
                self.state(r, Node::Zero, 0);
            }
        }
        self.settle(out);
    }

    fn remainder_by_a_power_of_two(&self, out: u32, dividend: u32, rounded: u32) {
        let d = {
            let scope = self.scope.borrow();
            let Some(&(summed, mask)) = scope.masks.get(&rounded) else { return };
            let d = (mask as i64).wrapping_neg();
            if d < 2 || d.count_ones() != 1 {
                return;
            }
            let k = d.trailing_zeros() as u8;
            let Some(&(Node::Reg(p), Node::Reg(q), false)) = scope.sums.get(&summed) else { return };
            let Some(bias) = [(p, q), (q, p)].into_iter().find_map(|(y, bias)| (y == dividend).then_some(bias)) else { return };
            let Some(&(Shift::Logical, sign, fill)) = scope.shifts.get(&bias) else { return };
            if fill != 64 - k {
                return;
            }
            let spread = match scope.shifts.get(&sign) {
                Some(&(Shift::Arithmetic, y, by)) => y == dividend && by == k - 1,
                None => k == 1 && sign == dividend,
                _ => false,
            };
            if !spread {
                return;
            }
            d
        };
        self.remainder_bounds(out, dividend, d, false);
    }

    fn magic_unsigned_quotient(&self, quotient: u32, dividend: u32, d: u64) -> bool {
        let crate::opts::div_const::MU64 { mul_by, do_add, shift_by } = crate::opts::div_const::magic_u64(d);
        let scope = self.scope.borrow();
        let logical = |reg: u32, amount: u8| match scope.shifts.get(&reg) {
            Some(&(Shift::Logical, input, by)) if by == amount => Some(input),
            _ => None,
        };
        let high_of = |reg: u32| {
            scope.unsigned_highs.get(&reg).is_some_and(|&(a, b)| {
                (a == dividend && self.constant_of(b) == Some(mul_by as i64)) || (b == dividend && self.constant_of(a) == Some(mul_by as i64))
            })
        };
        let shift_by = shift_by as u8;
        if !do_add {
            let Some(q0) = (if shift_by == 0 { Some(quotient) } else { logical(quotient, shift_by) }) else { return false };
            return high_of(q0);
        }
        let Some(q3) = (match shift_by {
            0 | 1 => Some(logical(quotient, 0).unwrap_or(quotient)),
            more => logical(quotient, more - 1),
        }) else {
            return false;
        };
        let Some(&(Node::Reg(a), Node::Reg(b), false)) = scope.sums.get(&q3) else { return false };
        [(a, b), (b, a)].into_iter().any(|(q0, q2)| {
            high_of(q0)
                && logical(q2, 1).is_some_and(|q1| matches!(scope.sums.get(&q1), Some(&(Node::Reg(n), Node::Reg(h), true)) if n == dividend && h == q0))
        })
    }

    fn magic_signed_quotient(&self, quotient: u32, dividend: u32, d: i64) -> bool {
        let crate::opts::div_const::MS64 { mul_by, shift_by } = crate::opts::div_const::magic_s64(d);
        let scope = self.scope.borrow();
        let shifted = |reg: u32, shift: Shift, amount: u8| match scope.shifts.get(&reg) {
            Some(&(way, input, by)) if way == shift && by == amount => Some(input),
            _ => None,
        };
        let Some(&(Node::Reg(a), Node::Reg(b), false)) = scope.sums.get(&quotient) else { return false };
        let Some(q3) = [(a, b), (b, a)].into_iter().find_map(|(sign, q3)| (shifted(sign, Shift::Logical, 63) == Some(q3)).then_some(q3)) else {
            return false;
        };
        let Some(q2) = (match shift_by {
            0 => Some(shifted(q3, Shift::Arithmetic, 0).unwrap_or(q3)),
            by => shifted(q3, Shift::Arithmetic, by as u8),
        }) else {
            return false;
        };
        let high_of = |reg: u32| {
            scope.highs.get(&reg).is_some_and(|&(p, m)| (p == dividend && self.constant_of(m) == Some(mul_by)) || (m == dividend && self.constant_of(p) == Some(mul_by)))
        };
        if d > 0 && mul_by < 0 {
            matches!(scope.sums.get(&q2), Some(&(Node::Reg(p), Node::Reg(r), false)) if (high_of(p) && r == dividend) || (high_of(r) && p == dividend))
        } else if d < 0 && mul_by > 0 {
            matches!(scope.sums.get(&q2), Some(&(Node::Reg(p), Node::Reg(r), true)) if high_of(p) && r == dividend)
        } else {
            high_of(q2)
        }
    }

    pub(crate) fn multiplied(&self, out: u32, a: u32, b: u32, added: Option<u32>) {
        {
            let mut scope = self.scope.borrow_mut();
            scope.products.insert(out, (a, b));
            for factor in [a, b] {
                let known_by = scope.products_of.entry(factor).or_default();
                if !known_by.contains(&out) {
                    known_by.push(out);
                }
            }
        }
        self.product_bounds(out);
        self.summed(out, added.map_or(Node::Zero, Node::Reg), Node::Product(out), false);
    }

    pub(crate) fn high(&self, out: u32, a: u32, b: u32) {
        self.scope.borrow_mut().highs.insert(out, (a, b));
    }

    pub(crate) fn sign(&self, out: u32, input: u32) {
        self.scope.borrow_mut().signs.insert(out, input);
    }

    fn state_once(&self, x: Node, y: Node, c: i64) -> bool {
        if self.scope.borrow().differences.stated(x, y, c) {
            return false;
        }
        self.state(x, y, c);
        true
    }

    fn product_bounds(&self, out: u32) {
        let Some((a, b)) = self.scope.borrow().products.get(&out).copied() else {
            return;
        };
        let product = Node::Product(out);
        let (left, right) = (Node::Reg(a), Node::Reg(b));
        if !self.known(product) || !self.known(left) || !self.known(right) {
            return;
        }
        let tightest = |x: Node, y: Node| self.scope.borrow().differences.tightest_within(x, y, NEARBY);
        let nearby = |x: Node, y: Node, c: i64| tightest(x, y).is_some_and(|d| d <= c);
        let signs = |node: Node| (nearby(Node::Zero, node, 0), nearby(node, Node::Zero, 0));
        let ((a_nonneg, a_nonpos), (b_nonneg, b_nonpos)) = (signs(left), signs(right));
        if (a_nonneg && b_nonneg) || (a_nonpos && b_nonpos) {
            self.state_once(Node::Zero, product, 0);
        }
        if (a_nonneg && b_nonpos) || (a_nonpos && b_nonneg) {
            self.state_once(product, Node::Zero, 0);
        }
        for (factor, other) in [(left, right), (right, left)] {
            let (Some(high), Some(low)) = (tightest(factor, Node::Zero), tightest(Node::Zero, factor)) else {
                continue;
            };
            if high < 0 || i128::from(high) != -i128::from(low) {
                continue;
            }
            let times = i128::from(high);
            if let Some(most) = tightest(other, Node::Zero).and_then(|most| i64::try_from(i128::from(most) * times).ok()) {
                self.state_once(product, Node::Zero, most);
            }
            if let Some(least) = tightest(Node::Zero, other).and_then(|least| i64::try_from(i128::from(least) * times).ok()) {
                self.state_once(Node::Zero, product, least);
            }
        }
        let sharing: Vec<(u32, u32, u32)> = {
            let scope = self.scope.borrow();
            let mut seen: crate::FxHashSet<u32> = Default::default();
            let mut found = Vec::new();
            for factor in [a, b] {
                for &y in scope.products_of.get(&factor).into_iter().flatten() {
                    if y != out && seen.insert(y) {
                        let (p, q) = scope.products[&y];
                        found.push((y, p, q));
                    }
                }
            }
            found
        };
        for (y, p, q) in sharing {
            let other = Node::Product(y);
            if !self.known(other) {
                continue;
            }
            let (shared, mine, theirs) = match (p == a, q == a, p == b) {
                (true, _, _) => (a, b, q),
                (_, true, _) => (a, b, p),
                (_, _, true) => (b, a, q),
                _ => (b, a, p),
            };
            let (nonneg, nonpos) = signs(Node::Reg(shared));
            let (mine, theirs) = (Node::Reg(mine), Node::Reg(theirs));
            if mine == theirs || (nearby(mine, theirs, 0) && nearby(theirs, mine, 0)) {
                self.state_once(product, other, 0);
                self.state_once(other, product, 0);
                continue;
            }
            if tightest(mine, theirs).is_some_and(|c| c <= 0) {
                if nonneg {
                    self.state_once(product, other, 0);
                }
                if nonpos {
                    self.state_once(other, product, 0);
                }
            }
            if tightest(theirs, mine).is_some_and(|c| c <= 0) {
                if nonneg {
                    self.state_once(other, product, 0);
                }
                if nonpos {
                    self.state_once(product, other, 0);
                }
            }
        }
    }

    fn sum_bounds(&self, out: u32, left: Node, right: Node, subtracted: bool, certified: bool, fresh: bool) {
        let x = Node::Reg(out);
        if self.scope.borrow().exact.contains(&out) || !self.known(left) || !self.known(right) {
            return;
        }
        for node in [left, right] {
            match node {
                Node::Product(product) => self.product_bounds(product),
                Node::Reg(_) => {
                    self.derive(node);
                }
                _ => {}
            }
        }
        let (above_a, below_a, above_b, below_b, sums) = {
            let scope = self.scope.borrow();
            let differences = &scope.differences;
            let maps = [
                differences.reach(left, false, NEARBY),
                differences.reach(left, true, NEARBY),
                differences.reach(right, false, NEARBY),
                differences.reach(right, true, NEARBY),
            ];
            let mut seen: crate::FxHashSet<u32> = Default::default();
            let mut sums: Vec<(u32, Node, Node)> = Vec::new();
            for operand in maps.iter().flat_map(|map| map.keys()) {
                for &y in scope.sums_of.get(operand).into_iter().flatten() {
                    let (p, q, way) = scope.sums[&y];
                    if y != out && way == subtracted && scope.exact.contains(&y) && seen.insert(y) {
                        sums.push((y, p, q));
                    }
                }
            }
            let [above_a, below_a, above_b, below_b] = maps;
            (above_a, below_a, above_b, below_b, sums)
        };
        let unbounded = |node: Node| match node {
            Node::Product(_) => (i128::from(i64::MIN) - 1, i128::from(i64::MAX) + 1),
            _ => (i128::from(i64::MIN), i128::from(i64::MAX)),
        };
        let lowest = |above: &crate::FxHashMap<Node, i64>, node: Node| above.get(&Node::Zero).map_or(unbounded(node).0, |&c| -i128::from(c));
        let highest = |below: &crate::FxHashMap<Node, i64>, node: Node| below.get(&Node::Zero).map_or(unbounded(node).1, |&c| i128::from(c));
        let (least, most) = match subtracted {
            false => (lowest(&above_a, left) + lowest(&above_b, right), highest(&below_a, left) + highest(&below_b, right)),
            true => (lowest(&above_a, left) - highest(&below_b, right), highest(&below_a, left) - lowest(&above_b, right)),
        };
        let fits = certified || (least >= i128::from(i64::MIN) && most <= i128::from(i64::MAX));
        let pristine = fresh || {
            let differences = &self.scope.borrow().differences;
            differences.adjacent(x, false).is_empty() && differences.adjacent(x, true).is_empty()
        };
        if !fits && !pristine {
            return;
        }
        let mark = self.mark();
        match subtracted {
            false => {
                if let Some(&high) = below_b.get(&Node::Zero) {
                    self.state(x, left, high);
                }
                if let Some(&low) = above_b.get(&Node::Zero) {
                    self.state(left, x, low);
                }
                if let Some(&high) = below_a.get(&Node::Zero) {
                    self.state(x, right, high);
                }
                if let Some(&low) = above_a.get(&Node::Zero) {
                    self.state(right, x, low);
                }
            }
            true => {
                if let Some(&low) = above_b.get(&Node::Zero) {
                    self.state(x, left, low);
                }
                if let Some(&high) = below_b.get(&Node::Zero) {
                    self.state(left, x, high);
                }
            }
        }
        let added = |c: Option<&i64>, d: Option<&i64>| c.and_then(|c| d.and_then(|d| c.checked_add(*d)));
        for (y, p, q) in sums {
            let sum = Node::Reg(y);
            if !self.known(sum) {
                continue;
            }
            let (over, under) = match subtracted {
                false => (
                    [added(below_a.get(&p), below_b.get(&q)), added(below_a.get(&q), below_b.get(&p))],
                    [added(above_a.get(&p), above_b.get(&q)), added(above_a.get(&q), above_b.get(&p))],
                ),
                true => ([added(below_a.get(&p), above_b.get(&q)), None], [added(above_a.get(&p), below_b.get(&q)), None]),
            };
            if let Some(c) = over.into_iter().flatten().min() {
                self.state(x, sum, c);
            }
            if let Some(c) = under.into_iter().flatten().min() {
                self.state(sum, x, c);
            }
        }
        let bounded = fits || {
            let differences = &self.scope.borrow().differences;
            differences.tightest(x, Node::Zero).is_some() && differences.tightest(Node::Zero, x).is_some()
        };
        if bounded {
            let mut scope = self.scope.borrow_mut();
            scope.exact.insert(out);
            scope.settled.push(out);
        } else {
            self.restore(mark);
        }
    }

    fn state(&self, x: Node, y: Node, c: i64) {
        self.scope.borrow_mut().differences.bound(x, y, c);
    }

    fn consistent(&self) -> bool {
        self.scope.borrow().differences.consistent()
    }

    fn enter(&self, block: BlockIndex) {
        let mut scope = self.scope.borrow_mut();
        let defined = scope.defined.len();
        scope.entered.insert(block.index(), defined);
    }

    fn entered(&self, block: BlockIndex) -> Option<usize> {
        self.scope.borrow().entered.get(&block.index()).copied()
    }

    fn float_equal_before(&self, reg: u32, mark: Option<usize>) -> Option<u64> {
        let constants = {
            let scope = self.scope.borrow();
            let before = &scope.defined[..mark?.min(scope.defined.len())];
            if before.contains(&reg) {
                return None;
            }
            scope.float_constants.clone()
        };
        let float = Node::Float(reg);
        constants.into_iter().find(|&bits| {
            let constant = Node::FloatConst(bits);
            self.holds(float, constant, 0) && self.holds(constant, float, 0)
        })
    }

    fn equal_before(&self, reg: u32, mark: Option<usize>) -> Option<(u32, i64)> {
        let scope = self.scope.borrow();
        let before = &scope.defined[..mark?.min(scope.defined.len())];
        if before.contains(&reg) {
            return None;
        }
        let above = scope.differences.reach(Node::Reg(reg), false, usize::MAX);
        let below = scope.differences.reach(Node::Reg(reg), true, usize::MAX);
        before.iter().find_map(|&z| {
            let (a, b) = (above.get(&Node::Reg(z))?, below.get(&Node::Reg(z))?);
            (*a == b.checked_neg()?).then_some((z, *a))
        })
    }

    pub(crate) fn chosen(&self, out: u32, left: Node, right: Node, added_to_b: i64, condition: Option<Condition>) {
        if !self.known(left) || !self.known(right) {
            return;
        }
        let chosen = Node::Reg(out);
        let tightest = |x: Node, y: Node| self.scope.borrow().differences.tightest(x, y);
        for (x, added_to_x, y, added_to_y) in [(left, 0, right, added_to_b), (right, added_to_b, left, 0)] {
            if let Some(c) = tightest(y, x).and_then(|c| c.checked_add(added_to_y)) {
                self.state(chosen, x, c.max(added_to_x));
            }
            if let Some(c) = tightest(x, y).and_then(|c| c.checked_sub(added_to_y)) {
                self.state(x, chosen, c.max(-added_to_x));
            }
        }
        let Some(condition) = condition else {
            return;
        };
        if let Condition::Compare { cc, lhs, rhs } = condition
            && added_to_b == 0
        {
            use ir::condcodes::IntCC::*;
            let as_node = |operand: Operand| match operand {
                Operand::Reg(reg) => Some(Node::Reg(reg)),
                Operand::Imm(0) => Some(Node::Zero),
                Operand::Imm(_) => None,
            };
            let least = match cc {
                SignedLessThan | SignedLessThanOrEqual => Some(true),
                SignedGreaterThan | SignedGreaterThanOrEqual => Some(false),
                _ => None,
            };
            let extreme = match (as_node(lhs), as_node(rhs), least) {
                (Some(l), Some(r), Some(least)) if (l, r) == (left, right) => Some(least),
                (Some(l), Some(r), Some(least)) if (l, r) == (right, left) => Some(!least),
                _ => None,
            };
            match extreme {
                Some(true) => {
                    self.state(chosen, left, 0);
                    self.state(chosen, right, 0);
                    if let (Some(a), Some(b)) = (tightest(Node::Zero, left), tightest(Node::Zero, right)) {
                        self.state(Node::Zero, chosen, a.max(b));
                    }
                }
                Some(false) => {
                    self.state(left, chosen, 0);
                    self.state(right, chosen, 0);
                    if let (Some(a), Some(b)) = (tightest(left, Node::Zero), tightest(right, Node::Zero)) {
                        self.state(chosen, Node::Zero, a.max(b));
                    }
                }
                None => {}
            }
        }
        let earlier: Vec<(u32, Node, Node, i64, bool)> = {
            let scope = self.scope.borrow();
            scope
                .selections
                .iter()
                .filter_map(|&(decided, other, p, q, added)| match decided {
                    decided if decided == condition => Some((other, p, q, added, false)),
                    decided if decided == condition.negated() => Some((other, p, q, added, true)),
                    _ => None,
                })
                .collect()
        };
        let apart = |x: Node, added_to_x: i64, y: Node, added_to_y: i64| {
            tightest(x, y).and_then(|c| i64::try_from(i128::from(c) + i128::from(added_to_x) - i128::from(added_to_y)).ok())
        };
        for (other, p, q, added, swapped) in earlier {
            if !self.known(Node::Reg(other)) {
                continue;
            }
            let (p, added_to_p, q, added_to_q) = match swapped {
                false => (p, 0, q, added),
                true => (q, added, p, 0),
            };
            if let (Some(taken), Some(not_taken)) = (apart(left, 0, p, added_to_p), apart(right, added_to_b, q, added_to_q)) {
                self.state(chosen, Node::Reg(other), taken.max(not_taken));
            }
            if let (Some(taken), Some(not_taken)) = (apart(p, added_to_p, left, 0), apart(q, added_to_q, right, added_to_b)) {
                self.state(Node::Reg(other), chosen, taken.max(not_taken));
            }
        }
        self.scope.borrow_mut().selections.push((condition, out, left, right, added_to_b));
    }

    pub(crate) fn slot_at(&self, offsets: &crate::entity::PrimaryMap<ir::StackSlot, u32>, off: i64) -> Option<Fact> {
        let (slot, base) = offsets.iter().find(|&(slot, &base)| {
            let size = i64::from(self.function.sized_stack_slots[slot].size);
            i64::from(base) <= off && off < i64::from(base) + size
        })?;
        let fact = self.function.sized_stack_slots[slot].fact.as_ref()?;
        self.offset(fact, 64, off - i64::from(*base))
    }

    pub(crate) fn equate(&self, out: u32, input: Option<u32>, k: i64) {
        if k == i64::MIN {
            return;
        }
        let defined = Node::Reg(out);
        let Some(reg) = input else {
            self.state(defined, Node::Zero, k);
            self.state(Node::Zero, defined, -k);
            return;
        };
        let input = Node::Reg(reg);
        let registered = {
            let mut scope = self.scope.borrow_mut();
            let waiting = scope.pending.entry(reg).or_default();
            let registered = waiting.contains(&(out, k));
            if !registered {
                waiting.push((out, k));
            }
            registered
        };
        if !registered {
            let alike: Vec<u32> = {
                let scope = self.scope.borrow();
                scope.pending[&reg].iter().filter(|&&(other, added)| other != out && added == k).map(|&(other, _)| other).collect()
            };
            for other in alike {
                if self.known(Node::Reg(other)) {
                    self.state(defined, Node::Reg(other), 0);
                    self.state(Node::Reg(other), defined, 0);
                }
            }
            self.scope.borrow_mut().offsets.insert(out, (reg, k));
        }
        if self.offset_fits(reg, k) {
            self.state(defined, input, k);
            self.state(input, defined, -k);
        }
    }

    fn offset_fits(&self, input: u32, k: i64) -> bool {
        if k == 0 {
            return true;
        }
        let (k, max) = (i128::from(k), i128::from(i64::MAX));
        let qualifies = |z: Node, c: i64| match (k > 0, z) {
            (true, Node::Zero) => i128::from(c) <= max - k,
            (true, _) => i128::from(c) <= -k,
            (false, Node::Zero) => i128::from(c) <= max + 1 + k,
            (false, _) => i128::from(c) <= k,
        };
        let differences = &self.scope.borrow().differences;
        let (node, reversed) = (Node::Reg(input), k > 0);
        differences.adjacent(node, reversed).into_iter().any(|(z, c)| qualifies(z, c))
            || differences.reach(node, reversed, NEARBY).iter().any(|(&z, &c)| qualifies(z, c))
    }

    fn settle(&self, input: u32) {
        self.settle_node(Node::Reg(input));
    }

    fn settle_node(&self, node: Node) {
        if self.scope.borrow().settling.contains(&node) {
            return;
        }
        self.scope.borrow_mut().settling.push(node);
        if let Node::Reg(input) = node {
            let waiting = self.scope.borrow().pending.get(&input).cloned().unwrap_or_default();
            for (out, k) in waiting {
                let out_node = Node::Reg(out);
                if !self.known(out_node) {
                    continue;
                }
                if !self.scope.borrow().differences.holds(out_node, node, k) {
                    self.equate(out, Some(input), k);
                }
                if self.scope.borrow().differences.holds(out_node, node, k) {
                    self.settle_node(out_node);
                }
            }
            let products = self.scope.borrow().products_of.get(&input).cloned().unwrap_or_default();
            for product in products {
                if self.known(Node::Product(product)) {
                    self.product_bounds(product);
                    self.settle_node(Node::Product(product));
                }
            }
        }
        let sums = self.scope.borrow().sums_of.get(&node).cloned().unwrap_or_default();
        for sum in sums {
            let known = {
                let scope = self.scope.borrow();
                match scope.sums.get(&sum) {
                    Some(&(left, right, subtracted)) if scope.exact.contains(&sum) => Some((left, right, subtracted)),
                    _ => None,
                }
            };
            if let Some((left, right, subtracted)) = known
                && self.known(Node::Reg(sum))
                && self.refresh_constants(sum, left, right, subtracted)
            {
                self.settle_node(Node::Reg(sum));
            }
        }
        self.scope.borrow_mut().settling.pop();
    }

    fn refresh_constants(&self, out: u32, left: Node, right: Node, subtracted: bool) -> bool {
        let tightest = |x: Node, y: Node| self.scope.borrow().differences.tightest_within(x, y, NEARBY);
        let x = Node::Reg(out);
        let mut changed = false;
        match subtracted {
            false => {
                if let Some(high) = tightest(right, Node::Zero) {
                    changed |= self.state_once(x, left, high);
                }
                if let Some(low) = tightest(Node::Zero, right) {
                    changed |= self.state_once(left, x, low);
                }
                if let Some(high) = tightest(left, Node::Zero) {
                    changed |= self.state_once(x, right, high);
                }
                if let Some(low) = tightest(Node::Zero, left) {
                    changed |= self.state_once(right, x, low);
                }
            }
            true => {
                if let Some(low) = tightest(Node::Zero, right) {
                    changed |= self.state_once(x, left, low);
                }
                if let Some(high) = tightest(right, Node::Zero) {
                    changed |= self.state_once(left, x, high);
                }
            }
        }
        changed
    }

    fn certified(&self, reg: u32) {
        let sum = self.scope.borrow().sums.get(&reg).copied();
        if let Some((a, b, subtracted)) = sum {
            self.sum_bounds(reg, a, b, subtracted, true, false);
            return;
        }
        let offset = self.scope.borrow().offsets.get(&reg).copied();
        if let Some((input, k)) = offset
            && self.known(Node::Reg(input))
        {
            self.state(Node::Reg(reg), Node::Reg(input), k);
            self.state(Node::Reg(input), Node::Reg(reg), -k);
        }
    }

    fn settle_nodes(&self, nodes: &[Node]) {
        for node in nodes {
            if let Node::Reg(reg) = node {
                self.settle(*reg);
            }
        }
    }

    pub(crate) fn branch_on(&self, taken: BlockIndex, not_taken: BlockIndex, condition: Condition) {
        self.scope.borrow_mut().branch = Some((taken, not_taken, condition));
    }

    pub(crate) fn scaled(&self, out: u32, input: u32, factor: u32) {
        if factor == 1 {
            self.equate(out, Some(input), 0);
        }
        self.scope.borrow_mut().scaled.insert(out, (input, factor));
    }

    pub(crate) fn conditions(&self, reg: u32) -> Option<Vec<Condition>> {
        self.scope.borrow().compares.get(&reg).cloned()
    }

    pub(crate) fn compared(&self, reg: u32, conditions: Vec<Condition>) {
        self.scope.borrow_mut().compares.insert(reg, conditions);
    }

    fn layout_of(&self, instance: u32) -> ArrayLayout {
        self.scope.borrow().instances[instance as usize].layout.clone()
    }

    fn root_instance(&self, layout: ArrayLayout, reg: u32) -> PccResult<u32> {
        let with_capacity = layout.capacity_offset.is_some();
        let instance = self.start_instance(layout, reg)?;
        self.state(Node::LengthOf(reg), self.length(instance), 0);
        self.state(self.length(instance), Node::LengthOf(reg), 0);
        if with_capacity {
            self.state(Node::CapacityOf(reg), self.capacity(instance), 0);
            self.state(self.capacity(instance), Node::CapacityOf(reg), 0);
        }
        Ok(instance)
    }

    fn start_instance(&self, layout: ArrayLayout, root: u32) -> PccResult<u32> {
        ensure!(layout.valid(), UnsupportedFact);
        let (longest, shortest) = (layout.longest, layout.shortest);
        let rooted = self.scope.borrow().rooted.get(&root).copied();
        let instance = match rooted {
            Some(instance) => {
                self.scope.borrow_mut().instances[instance as usize].layout = layout;
                instance
            }
            None => {
                let instance = self.add_instance(layout, root);
                self.scope.borrow_mut().rooted.insert(root, instance);
                instance
            }
        };
        let length = Node::Length(instance);
        self.state(length, Node::Zero, longest as i64);
        self.state(Node::Zero, length, -(shortest as i64));
        if self.scope.borrow().instances[instance as usize].layout.capacity_offset.is_some() {
            let capacity = Node::Capacity(instance);
            self.state(length, capacity, 0);
            self.state(capacity, Node::Zero, longest as i64);
        }
        Ok(instance)
    }

    fn add_instance(&self, layout: ArrayLayout, root: u32) -> u32 {
        let mut scope = self.scope.borrow_mut();
        scope.instances.push(Instance { layout, root });
        let instance = scope.instances.len() as u32 - 1;
        scope.current.push(instance);
        instance
    }

    pub(crate) fn current(&self, instance: u32) -> u32 {
        self.scope.borrow().current[instance as usize]
    }

    fn length(&self, instance: u32) -> Node {
        Node::Length(self.current(instance))
    }

    fn capacity(&self, instance: u32) -> Node {
        Node::Capacity(self.current(instance))
    }

    fn field_at(min: &Expr, max: &Expr, offset: Option<u64>) -> bool {
        let offset = offset.and_then(|offset| i64::try_from(offset).ok());
        offset.is_some() && min.as_constant() == offset && max.as_constant() == offset
    }

    pub(crate) fn note_store(&self, address: &Fact, access_ty: ir::Type, stored: Option<Operand>) -> PccResult<()> {
        let Fact::InArray { instance, min, max, .. } = address else {
            return Ok(());
        };
        let layout = self.layout_of(*instance);
        ensure!(!Self::field_at(min, max, layout.capacity_offset), WriteToReadOnlyField);
        if access_ty != I64 || !Self::field_at(min, max, Some(layout.length_offset)) {
            return Ok(());
        }
        let Some((node, k)) = stored.and_then(|stored| self.operand(stored)) else { bail!(LengthBeyondCapacity) };
        let capacity = self.capacity(*instance);
        let within = layout.capacity_offset.is_some() && k.checked_neg().is_some_and(|under| self.holds(node, capacity, under));
        ensure!(within, LengthBeyondCapacity);
        let longest = layout.longest;
        let root = self.scope.borrow().instances[*instance as usize].root;
        let replaced = self.add_instance(layout, root);
        {
            let mut scope = self.scope.borrow_mut();
            let was = scope.current[*instance as usize];
            scope.regenerated.push((*instance, was));
            scope.current[*instance as usize] = replaced;
        }
        let length = Node::Length(replaced);
        self.state(length, Node::Zero, longest as i64);
        self.state(Node::Zero, length, 0);
        self.state(length, node, k);
        self.state(node, length, -k);
        let kept = Node::Capacity(replaced);
        self.state(kept, capacity, 0);
        self.state(capacity, kept, 0);
        self.state(length, kept, 0);
        Ok(())
    }

    pub(crate) fn note_load(&self, address: &Fact, access_ty: ir::Type, result: Option<u32>, added: i64) {
        let (Some(reg), Fact::InArray { instance, min, max, .. }) = (result, address) else {
            return;
        };
        let layout = self.layout_of(*instance);
        if access_ty != I64 {
            return;
        }
        if Self::field_at(min, max, Some(layout.length_offset)) {
            self.scope.borrow_mut().loaded_length = Some((reg, *instance, added));
        }
        if added == 0 && Self::field_at(min, max, layout.capacity_offset) {
            self.scope.borrow_mut().loaded_capacity = Some((reg, *instance));
        }
    }

    fn equate_capacity(&self, reg: u32, instance: u32) {
        let (reg, capacity) = (Node::Reg(reg), self.capacity(instance));
        self.state(reg, capacity, 0);
        self.state(capacity, reg, 0);
        self.settle_nodes(&[reg]);
    }

    fn grown(&self, instance: u32) {
        self.state(self.length(instance), self.capacity(instance), -1);
    }

    fn equate_length(&self, reg: u32, instance: u32, added: i64) {
        let (reg, length) = (Node::Reg(reg), self.length(instance));
        if added == i64::MIN {
            return;
        }
        self.state(reg, length, added);
        self.state(length, reg, -added);
        self.settle_nodes(&[reg]);
    }

    fn mark(&self) -> Mark {
        let scope = self.scope.borrow();
        Mark {
            bounds: scope.differences.mark(),
            defined: scope.defined.len(),
            constants: scope.float_constants.len(),
            regenerated: scope.regenerated.len(),
            exact: scope.settled.len(),
            wholes: scope.whole_log.len(),
        }
    }

    fn restore(&self, mark: Mark) {
        let mut scope = self.scope.borrow_mut();
        scope.differences.restore(mark.bounds);
        while scope.defined.len() > mark.defined {
            let reg = scope.defined.pop().expect("a register was defined past the mark");
            scope.in_scope[reg as usize] = false;
        }
        scope.float_constants.truncate(mark.constants);
        while scope.regenerated.len() > mark.regenerated {
            let (instance, was) = scope.regenerated.pop().expect("an instance was regenerated past the mark");
            scope.current[instance as usize] = was;
        }
        while scope.settled.len() > mark.exact {
            let out = scope.settled.pop().expect("a sum was settled past the mark");
            scope.exact.remove(&out);
        }
        while scope.whole_log.len() > mark.wholes {
            let reg = scope.whole_log.pop().expect("a float was shown whole past the mark");
            scope.wholes.remove(&reg);
        }
    }

    fn whole(&self, reg: u32) -> bool {
        self.scope.borrow().wholes.contains(&reg)
    }

    fn set_whole(&self, reg: u32) {
        {
            let mut scope = self.scope.borrow_mut();
            if !scope.wholes.insert(reg) {
                return;
            }
            scope.whole_log.push(reg);
        }
        for (out, from) in self.known_conversions() {
            if from == reg {
                self.whole_converted(out, from);
                self.settle(out);
            }
        }
    }

    fn whole_value(&self, reg: u32) -> bool {
        self.scope.borrow().float_values.get(&reg).is_some_and(|&bits| whole_constant(bits).is_some())
    }

    fn whole_converted(&self, out: u32, from: u32) {
        if !self.whole(from) {
            return;
        }
        let (constants, lengths): (Vec<u64>, Vec<(u32, u32)>) = {
            let scope = self.scope.borrow();
            (scope.float_constants.clone(), scope.float_of.iter().map(|(&f, &l)| (f, l)).collect())
        };
        let float = Node::Float(from);
        let image = Node::Reg(out);
        for bits in constants {
            let Some(c) = whole_constant(bits) else { continue };
            let constant = Node::FloatConst(bits);
            if c > i64::MIN && self.holds(float, constant, -1) {
                self.state(image, Node::Zero, c - 1);
            }
            if c < i64::MAX && self.holds(constant, float, -1) {
                self.state(Node::Zero, image, -(c + 1));
            }
        }
        for (converted, whole) in lengths {
            if !self.known(Node::Float(converted)) || !self.known(Node::Reg(whole)) {
                continue;
            }
            if self.holds(float, Node::Float(converted), -1) && self.holds(Node::Zero, Node::Reg(whole), i64::MAX) {
                self.state(image, Node::Reg(whole), -1);
            }
            if self.holds(Node::Float(converted), float, -1) && self.holds(Node::Reg(whole), Node::Zero, i64::MAX - 1) {
                self.state(Node::Reg(whole), image, -1);
            }
        }
    }

    fn passed(node: Node, passed: &crate::FxHashMap<u32, u32>) -> Node {
        match node {
            Node::Reg(reg) => Node::Reg(passed.get(&reg).copied().unwrap_or(reg)),
            other => other,
        }
    }

    fn mentions(fact: &Fact, regs: &crate::FxHashMap<u32, u32>) -> bool {
        match fact {
            Fact::DynamicRange { min, max, .. } | Fact::InArray { min, max, .. } => {
                [min, max].into_iter().any(|expr| expr.base.is_some_and(|base| regs.contains_key(&base)))
            }
            _ => false,
        }
    }

    fn bounds(fact: &Fact, this: Node, passed: &crate::FxHashMap<u32, u32>) -> Option<Vec<Bound>> {
        match fact {
            Fact::Range {
                bit_width: 64,
                min,
                max,
            } => {
                let (low, high) = (*min as i64, *max as i64);
                (low <= high && low != i64::MIN).then(|| vec![(this, Node::Zero, high), (Node::Zero, this, -low)])
            }
            Fact::DynamicRange {
                bit_width: 64,
                min,
                max,
            } => {
                let bound = |expr: &Expr| match expr.base {
                    None => Some((Node::Zero, expr.offset)),
                    Some(reg) if expr.scale == 1 => Some((FactContext::passed(Node::Reg(reg), passed), expr.offset)),
                    Some(_) => None,
                };
                let (low, low_offset) = bound(min)?;
                let (high, high_offset) = bound(max)?;
                (low_offset != i64::MIN).then(|| vec![(low, this, -low_offset), (this, high, high_offset)])
            }
            _ => None,
        }
    }

    fn define(&self, fact: Option<&Fact>, reg: u32, assumed: &[Bound]) -> PccResult<Option<Fact>> {
        let this = Node::Reg(reg);
        {
            let mut scope = self.scope.borrow_mut();
            scope.in_scope[reg as usize] = true;
            scope.defined.push(reg);
        }
        for &(x, y, c) in assumed {
            self.state(x, y, c);
        }
        for &(x, y, _) in assumed {
            self.settle_nodes(&[x, y]);
        }
        let none = crate::FxHashMap::default();
        match fact {
            Some(Fact::ArrayPointer { layout, offset, nullable, .. }) => {
                let instance = self.root_instance(layout.clone(), reg)?;
                Ok(Some(Fact::InArray {
                    instance,
                    min: Expr::constant(*offset),
                    max: Expr::constant(*offset),
                    nullable: *nullable,
                }))
            }
            Some(Fact::InArray { instance, .. }) if self.scope.borrow().rooted.get(&reg) == Some(instance) => {
                self.root_instance(self.layout_of(*instance), reg)?;
                Ok(None)
            }
            Some(fact) => {
                for (x, y, c) in FactContext::bounds(fact, this, &none).unwrap_or_default() {
                    self.state(x, y, c);
                }
                Ok(None)
            }
            None => Ok(None),
        }
    }

    fn operand(&self, operand: Operand) -> Option<(Node, i64)> {
        match operand {
            Operand::Reg(reg) => self.node(reg).map(|node| (node, 0)),
            Operand::Imm(k) => Some((Node::Zero, k)),
        }
    }

    fn refine(&self, condition: Condition) {
        match condition {
            Condition::Compare { cc, lhs, rhs } => {
                if let (Some(lhs), Some(rhs)) = (self.operand(lhs), self.operand(rhs)) {
                    self.refine_compare(cc, lhs, rhs);
                }
            }
            Condition::Holds(reg) => match self.conditions(reg) {
                Some(conditions) => {
                    for condition in conditions {
                        self.refine(condition);
                    }
                }
                None => {
                    let node = Node::Reg(reg);
                    if self.holds(Node::Zero, node, 0) {
                        self.state(Node::Zero, node, -1);
                    }
                    if self.holds(node, Node::Zero, 0) {
                        self.state(node, Node::Zero, -1);
                    }
                    self.settle(reg);
                }
            },
            Condition::Fails(reg) => match self.conditions(reg).as_deref() {
                Some([condition]) => self.refine(condition.negated()),
                Some(_) => {}
                None => {
                    let node = Node::Reg(reg);
                    self.state(node, Node::Zero, 0);
                    self.state(Node::Zero, node, 0);
                    self.settle(reg);
                }
            },
            Condition::Float { strict, lhs, rhs } => {
                self.state(Node::Float(lhs), Node::Float(rhs), if strict { -1 } else { 0 });
                self.float_lengths();
                self.float_conversions();
            }
            Condition::FloatEqual(a, b) => {
                self.state(Node::Float(a), Node::Float(b), 0);
                self.state(Node::Float(b), Node::Float(a), 0);
                if self.whole(a) || self.whole(b) {
                    self.set_whole(a);
                    self.set_whole(b);
                }
                self.float_lengths();
                self.float_conversions();
            }
            Condition::Fits(reg) => self.certified(reg),
            Condition::Overflows(_) | Condition::Unknown => {}
        }
    }

    fn float_constant(&self, bits: u64) -> Node {
        let value = f64::from_bits(bits);
        let node = Node::FloatConst(bits);
        let known: Vec<u64> = self.scope.borrow().float_constants.clone();
        if known.contains(&bits) || value.is_nan() {
            return node;
        }
        for other in known {
            let that = f64::from_bits(other);
            if value < that {
                self.state(node, Node::FloatConst(other), -1);
            } else if value > that {
                self.state(Node::FloatConst(other), node, -1);
            } else {
                self.state(node, Node::FloatConst(other), 0);
                self.state(Node::FloatConst(other), node, 0);
            }
        }
        self.scope.borrow_mut().float_constants.push(bits);
        node
    }

    pub(crate) fn float_const(&self, reg: u32, bits: u64) {
        if f64::from_bits(bits).is_nan() {
            return;
        }
        let constant = self.float_constant(bits);
        self.state(Node::Float(reg), constant, 0);
        self.state(constant, Node::Float(reg), 0);
        self.scope.borrow_mut().float_values.insert(reg, bits);
        if whole_constant(bits).is_some() {
            self.set_whole(reg);
        }
    }

    pub(crate) fn float_copy(&self, out: u32, from: u32) {
        self.state(Node::Float(out), Node::Float(from), 0);
        self.state(Node::Float(from), Node::Float(out), 0);
        if self.whole(from) {
            self.set_whole(out);
        }
    }

    pub(crate) fn float_from_int(&self, out: u32, from: u32) {
        self.scope.borrow_mut().float_of.insert(out, from);
        self.set_whole(out);
        self.float_lengths();
    }

    pub(crate) fn equate_lengths(&self, a: u32, b: u32) {
        self.state(self.length(a), self.length(b), 0);
        self.state(self.length(b), self.length(a), 0);
    }

    fn float_lengths(&self) {
        let (constants, lengths): (Vec<u64>, Vec<(u32, u32)>) = {
            let scope = self.scope.borrow();
            (scope.float_constants.clone(), scope.float_of.iter().map(|(&f, &l)| (f, l)).collect())
        };
        let exact = 1u64 << 53;
        for &(converted, whole) in &lengths {
            let float = Node::Float(converted);
            let int = Node::Reg(whole);
            if !self.known(float) || !self.known(int) {
                continue;
            }
            for &bits in &constants {
                let value = f64::from_bits(bits);
                if value < 0.0 || value != value.trunc() || value >= exact as f64 {
                    continue;
                }
                let (constant, c) = (Node::FloatConst(bits), value as i64);
                if self.holds(constant, float, -1) {
                    self.state(Node::Zero, int, -(c + 1));
                } else if self.holds(constant, float, 0) {
                    self.state(Node::Zero, int, -c);
                }
                if c >= 1 && self.holds(float, constant, -1) {
                    self.state(int, Node::Zero, c - 1);
                } else if self.holds(float, constant, 0) {
                    self.state(int, Node::Zero, c);
                }
            }
            for &(other_float, other_whole) in &lengths {
                if other_float == converted || !self.known(Node::Float(other_float)) || !self.known(Node::Reg(other_whole)) {
                    continue;
                }
                if self.holds(float, Node::Float(other_float), -1) {
                    self.state(int, Node::Reg(other_whole), -1);
                } else if self.holds(float, Node::Float(other_float), 0) && self.exactly_floated(int) {
                    self.state(int, Node::Reg(other_whole), 0);
                }
            }
            self.settle(whole);
        }
    }

    fn exactly_floated(&self, int: Node) -> bool {
        let exact = 1i64 << 53;
        self.holds(int, Node::Zero, exact) && self.holds(Node::Zero, int, exact)
    }

    fn float_nonnegative(&self, reg: u32) -> bool {
        let zero = self.float_constant(0);
        self.holds(zero, Node::Float(reg), 0)
    }

    pub(crate) fn float_sum(&self, out: u32, a: u32, b: u32) {
        if self.float_nonnegative(b) {
            self.state(Node::Float(a), Node::Float(out), 0);
        }
        if self.float_nonnegative(a) {
            self.state(Node::Float(b), Node::Float(out), 0);
        }
        if (self.whole(a) && self.whole_value(b)) || (self.whole(b) && self.whole_value(a)) {
            self.set_whole(out);
        }
    }

    pub(crate) fn float_difference(&self, out: u32, a: u32, b: u32) {
        if self.float_nonnegative(b) {
            self.state(Node::Float(out), Node::Float(a), 0);
        }
        if self.whole(a) && self.whole_value(b) {
            self.set_whole(out);
        }
    }

    pub(crate) fn converted(&self, out: u32, from: u32) {
        let (constants, lengths): (Vec<u64>, Vec<(u32, u32)>) = {
            let scope = self.scope.borrow();
            (scope.float_constants.clone(), scope.float_of.iter().map(|(&f, &l)| (f, l)).collect())
        };
        let float = Node::Float(from);
        let image = Node::Reg(out);
        for bits in constants {
            let constant = Node::FloatConst(bits);
            let value = f64::from_bits(bits);
            let truncated = value.trunc();
            let whole = truncated == value && truncated.abs() < i64::MAX as f64;
            if self.holds(constant, float, 0) && truncated >= i64::MIN as f64 {
                let mut least = if truncated >= i64::MAX as f64 { i64::MAX } else { truncated as i64 };
                if whole && least <= -1 && self.holds(constant, float, -1) {
                    least += 1;
                }
                self.state(Node::Zero, image, least.checked_neg().unwrap_or(i64::MAX));
            }
            if self.holds(float, constant, 0) && truncated <= i64::MAX as f64 {
                let mut most = if truncated <= i64::MIN as f64 { i64::MIN } else { truncated as i64 };
                if whole && most >= 1 && self.holds(float, constant, -1) {
                    most -= 1;
                }
                self.state(image, Node::Zero, most);
            }
        }
        let nonnegative = self.float_nonnegative(from);
        for (converted, whole) in lengths {
            if self.holds(float, Node::Float(converted), -1) {
                self.state(image, Node::Reg(whole), if nonnegative { -1 } else { 0 });
            }
        }
        self.scope.borrow_mut().conversions.insert(out, from);
        for (other, other_from) in self.known_conversions() {
            if other != out {
                self.order_conversions((out, from), (other, other_from));
            }
        }
        self.whole_converted(out, from);
        self.settle(out);
    }

    fn known_conversions(&self) -> Vec<(u32, u32)> {
        let scope = self.scope.borrow();
        scope
            .conversions
            .iter()
            .map(|(&out, &from)| (out, from))
            .filter(|&(out, from)| [out, from].iter().all(|&reg| scope.in_scope.get(reg as usize).copied().unwrap_or(false)))
            .collect()
    }

    fn order_conversions(&self, (a, a_from): (u32, u32), (b, b_from): (u32, u32)) -> bool {
        let mut changed = false;
        if self.holds(Node::Float(a_from), Node::Float(b_from), 0) {
            changed |= self.state_once(Node::Reg(a), Node::Reg(b), 0);
        }
        if self.holds(Node::Float(b_from), Node::Float(a_from), 0) {
            changed |= self.state_once(Node::Reg(b), Node::Reg(a), 0);
        }
        changed
    }

    fn float_conversions(&self) {
        let known = self.known_conversions();
        for (i, &a) in known.iter().enumerate() {
            for &b in &known[i + 1..] {
                if self.order_conversions(a, b) {
                    self.settle(a.0);
                    self.settle(b.0);
                }
            }
        }
    }

    fn refine_compare(&self, cc: ir::condcodes::IntCC, lhs: (Node, i64), rhs: (Node, i64)) {
        use ir::condcodes::IntCC::*;
        let at_most = |(x, xk): (Node, i64), (y, yk): (Node, i64), strict: i128| {
            if let Ok(c) = i64::try_from(i128::from(yk) - i128::from(xk) - strict) {
                self.state(x, y, c);
            }
        };
        let zero = (Node::Zero, 0);
        let nonnegative = |(x, xk): (Node, i64)| self.holds(Node::Zero, x, xk);
        match cc {
            SignedLessThan => at_most(lhs, rhs, 1),
            SignedLessThanOrEqual => at_most(lhs, rhs, 0),
            SignedGreaterThan => at_most(rhs, lhs, 1),
            SignedGreaterThanOrEqual => at_most(rhs, lhs, 0),
            Equal => {
                at_most(lhs, rhs, 0);
                at_most(rhs, lhs, 0);
            }
            UnsignedLessThan | UnsignedLessThanOrEqual if nonnegative(rhs) => {
                at_most(zero, lhs, 0);
                at_most(lhs, rhs, i128::from(cc == UnsignedLessThan));
            }
            UnsignedGreaterThan | UnsignedGreaterThanOrEqual if nonnegative(lhs) => {
                at_most(zero, rhs, 0);
                at_most(rhs, lhs, i128::from(cc == UnsignedGreaterThan));
            }
            _ => {}
        }
        if cc == Equal
            && let (Node::Reg(l), Node::Reg(r)) = (lhs.0, rhs.0)
            && lhs.1 == 0
            && rhs.1 == 0
        {
            let same = |x: u32, y: u32| x == y || (self.holds(Node::Reg(x), Node::Reg(y), 0) && self.holds(Node::Reg(y), Node::Reg(x), 0));
            for (high, sign) in [(l, r), (r, l)] {
                let (factors, product) = {
                    let scope = self.scope.borrow();
                    match (scope.highs.get(&high), scope.signs.get(&sign)) {
                        (Some(&factors), Some(&product)) => (factors, scope.products.get(&product).map(|&multiplied| (product, multiplied))),
                        _ => continue,
                    }
                };
                let (p, q) = factors;
                if let Some((product, (a, b))) = product
                    && ((same(a, p) && same(b, q)) || (same(a, q) && same(b, p)))
                {
                    self.certified(product);
                }
            }
        }
        self.settle_nodes(&[lhs.0, rhs.0]);
    }

    /// Whether `lhs` implies `rhs`.
    pub fn subsumes(&self, lhs: &Fact, rhs: &Fact) -> bool {
        match (lhs, rhs) {
            (l, r) if l == r => true,

            (
                Fact::Range {
                    bit_width: bw_lhs,
                    min: min_lhs,
                    max: max_lhs,
                },
                Fact::Range {
                    bit_width: bw_rhs,
                    min: min_rhs,
                    max: max_rhs,
                },
            ) => bw_lhs >= bw_rhs && max_lhs <= max_rhs && min_lhs >= min_rhs,

            (
                Fact::DynamicRange {
                    bit_width: bw_lhs,
                    min: min_lhs,
                    max: max_lhs,
                },
                Fact::DynamicRange {
                    bit_width: bw_rhs,
                    min: min_rhs,
                    max: max_rhs,
                },
            ) => bw_lhs == bw_rhs && Expr::le(max_lhs, max_rhs) && Expr::le(min_rhs, min_lhs),

            (
                Fact::Mem {
                    ty: ty_lhs,
                    min_offset: min_offset_lhs,
                    max_offset: max_offset_lhs,
                    nullable: nullable_lhs,
                },
                Fact::Mem {
                    ty: ty_rhs,
                    min_offset: min_offset_rhs,
                    max_offset: max_offset_rhs,
                    nullable: nullable_rhs,
                },
            ) => {
                ty_lhs == ty_rhs
                    && max_offset_lhs <= max_offset_rhs
                    && min_offset_lhs >= min_offset_rhs
                    && (!*nullable_lhs || *nullable_rhs)
            }

            (
                Fact::InArray {
                    instance: instance_lhs,
                    min: min_lhs,
                    max: max_lhs,
                    nullable: nullable_lhs,
                },
                Fact::InArray {
                    instance: instance_rhs,
                    min: min_rhs,
                    max: max_rhs,
                    nullable: nullable_rhs,
                },
            ) => {
                instance_lhs == instance_rhs
                    && Expr::le(max_lhs, max_rhs)
                    && Expr::le(min_rhs, min_lhs)
                    && (!*nullable_lhs || *nullable_rhs)
            }

            (
                Fact::InArray {
                    instance,
                    min,
                    max,
                    nullable: nullable_lhs,
                },
                Fact::ArrayPointer {
                    layout,
                    offset,
                    nullable: nullable_rhs,
                    ..
                },
            ) => {
                self.layout_of(*instance).fits(layout)
                    && min.as_constant() == Some(*offset)
                    && max.as_constant() == Some(*offset)
                    && (!*nullable_lhs || *nullable_rhs)
            }

            (
                Fact::ArrayPointer {
                    layout: layout_lhs,
                    offset: offset_lhs,
                    nullable: nullable_lhs,
                    ..
                },
                Fact::ArrayPointer {
                    layout: layout_rhs,
                    offset: offset_rhs,
                    nullable: nullable_rhs,
                    ..
                },
            ) => layout_lhs.fits(layout_rhs) && offset_lhs == offset_rhs && (!*nullable_lhs || *nullable_rhs),

            (
                Fact::Range {
                    bit_width,
                    min: 0,
                    max: 0,
                },
                Fact::InArray { nullable: true, .. } | Fact::ArrayPointer { nullable: true, .. },
            ) if *bit_width == self.pointer_width => true,

            _ => false,
        }
    }

    /// `subsumes`, with no fact implied by anything.
    pub fn subsumes_fact_optionals(&self, lhs: Option<&Fact>, rhs: Option<&Fact>) -> bool {
        match (lhs, rhs) {
            (None, None) => true,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (Some(lhs), Some(rhs)) => self.subsumes(lhs, rhs),
        }
    }

    /// The sum's fact.
    pub fn add(&self, lhs: &Fact, rhs: &Fact, add_width: u16) -> Option<Fact> {
        let result = match (lhs, rhs) {
            (
                Fact::Range {
                    bit_width: bw_lhs,
                    min: min_lhs,
                    max: max_lhs,
                },
                Fact::Range {
                    bit_width: bw_rhs,
                    min: min_rhs,
                    max: max_rhs,
                },
            ) if *bw_lhs == add_width && *bw_rhs == add_width => {
                let computed_min = min_lhs.checked_add(*min_rhs)?;
                let computed_max = max_lhs.checked_add(*max_rhs)?;
                (computed_max <= max_value_for_width(add_width)).then_some(Fact::Range {
                    bit_width: add_width,
                    min: computed_min,
                    max: computed_max,
                })
            }

            (
                Fact::Range {
                    bit_width: bw_max,
                    min,
                    max,
                },
                Fact::Mem {
                    ty,
                    min_offset,
                    max_offset,
                    nullable,
                },
            )
            | (
                Fact::Mem {
                    ty,
                    min_offset,
                    max_offset,
                    nullable,
                },
                Fact::Range {
                    bit_width: bw_max,
                    min,
                    max,
                },
            ) if *bw_max >= self.pointer_width
                && add_width >= *bw_max
                && (!*nullable || *max == 0) =>
            {
                let min_offset = min_offset.checked_add(*min)?;
                let max_offset = max_offset.checked_add(*max)?;
                Some(Fact::Mem {
                    ty: *ty,
                    min_offset,
                    max_offset,
                    nullable: *nullable,
                })
            }

            (
                Fact::Range {
                    bit_width: bw_static,
                    min: min_static,
                    max: max_static,
                },
                Fact::InArray {
                    instance,
                    min: min_dynamic,
                    max: max_dynamic,
                    nullable,
                },
            )
            | (
                Fact::InArray {
                    instance,
                    min: min_dynamic,
                    max: max_dynamic,
                    nullable,
                },
                Fact::Range {
                    bit_width: bw_static,
                    min: min_static,
                    max: max_static,
                },
            ) if *bw_static == self.pointer_width && (!*nullable || *max_static == 0) => {
                let min = min_dynamic.offset(i64::try_from(*min_static).ok()?)?;
                let max = max_dynamic.offset(i64::try_from(*max_static).ok()?)?;
                Some(Fact::InArray {
                    instance: *instance,
                    min,
                    max,
                    nullable: *nullable,
                })
            }

            _ => None,
        };

        trace!("add: {lhs:?} + {rhs:?} -> {result:?}");
        result
    }

    /// The zero extension's fact.
    pub fn uextend(&self, fact: &Fact, from_width: u16, to_width: u16) -> Option<Fact> {
        if from_width == to_width {
            return Some(fact.clone());
        }

        let result = match fact {
            Fact::Range {
                bit_width,
                min,
                max,
            } if *bit_width >= from_width
                && *min <= max_value_for_width(from_width)
                && *max <= max_value_for_width(from_width) =>
            {
                Some(Fact::Range {
                    bit_width: to_width,
                    min: *min,
                    max: *max,
                })
            }

            Fact::Range { .. } => Some(Fact::max_range_for_width_extended(from_width, to_width)),

            _ => None,
        };
        trace!("uextend: fact {fact:?} from {from_width} to {to_width} -> {result:?}");
        result
    }

    /// The sign extension's fact.
    pub fn sextend(&self, fact: &Fact, from_width: u16, to_width: u16) -> Option<Fact> {
        match fact {
            Fact::Range {
                bit_width,
                min: _,
                max,
            } if *bit_width == from_width && (*max & (1 << (*bit_width - 1)) == 0) => {
                self.uextend(fact, from_width, to_width)
            }
            _ => None,
        }
    }

    /// The truncation's fact.
    pub fn truncate(&self, fact: &Fact, from_width: u16, to_width: u16) -> Option<Fact> {
        if from_width == to_width {
            return Some(fact.clone());
        }

        trace!(
            "truncate: fact {:?} from {} to {}",
            fact, from_width, to_width
        );

        match fact {
            Fact::Range {
                bit_width,
                min,
                max,
            } if *bit_width == from_width => {
                let max_val = (1u64 << to_width) - 1;
                if *min <= max_val && *max <= max_val {
                    Some(Fact::Range {
                        bit_width: to_width,
                        min: *min,
                        max: *max,
                    })
                } else {
                    Some(Fact::Range {
                        bit_width: to_width,
                        min: 0,
                        max: max_val,
                    })
                }
            }
            _ => None,
        }
    }

    /// The product's fact.
    pub fn scale(&self, fact: &Fact, width: u16, factor: u32) -> Option<Fact> {
        let result = match fact {
            x if factor == 1 => Some(x.clone()),

            Fact::Range {
                bit_width,
                min,
                max,
            } if *bit_width == width => {
                let min = min.checked_mul(u64::from(factor))?;
                let max = max.checked_mul(u64::from(factor))?;
                if *bit_width < 64 && max > max_value_for_width(width) {
                    return None;
                }
                Some(Fact::Range {
                    bit_width: *bit_width,
                    min,
                    max,
                })
            }
            _ => None,
        };
        trace!("scale: {fact:?} * {factor} at width {width} -> {result:?}");
        result
    }

    /// The left shift's fact.
    pub fn shl(&self, fact: &Fact, width: u16, amount: u16) -> Option<Fact> {
        if amount >= 32 {
            return None;
        }
        let factor: u32 = 1 << amount;
        self.scale(fact, width, factor)
    }

    /// The offset value's fact.
    pub fn offset(&self, fact: &Fact, width: u16, offset: i64) -> Option<Fact> {
        if offset == 0 {
            return Some(fact.clone());
        }

        let compute_offset = |base: u64| -> Option<u64> {
            if offset >= 0 {
                base.checked_add(u64::try_from(offset).unwrap())
            } else {
                base.checked_sub(u64::try_from(-offset).unwrap())
            }
        };

        let result = match fact {
            Fact::Range {
                bit_width,
                min,
                max,
            } if *bit_width == width => {
                let min = compute_offset(*min)?;
                let max = compute_offset(*max)?;
                (max <= max_value_for_width(width)).then_some(Fact::Range {
                    bit_width: *bit_width,
                    min,
                    max,
                })
            }
            Fact::Mem {
                ty,
                min_offset: mem_min_offset,
                max_offset: mem_max_offset,
                nullable: false,
            } => {
                let min_offset = compute_offset(*mem_min_offset)?;
                let max_offset = compute_offset(*mem_max_offset)?;
                Some(Fact::Mem {
                    ty: *ty,
                    min_offset,
                    max_offset,
                    nullable: false,
                })
            }
            Fact::InArray {
                instance,
                min,
                max,
                nullable: false,
            } => {
                let min = min.offset(offset)?;
                let max = max.offset(offset)?;
                Some(Fact::InArray {
                    instance: *instance,
                    min,
                    max,
                    nullable: false,
                })
            }
            _ => None,
        };
        trace!("offset: {fact:?} + {offset} in width {width} -> {result:?}");
        result
    }

    pub(crate) fn index(&self, pointer: &Fact, index: u32, scale: u32) -> Option<Fact> {
        let Fact::InArray {
            instance,
            min,
            max,
            nullable: false,
        } = pointer
        else {
            return None;
        };
        let (low, high) = (min.as_constant()?, max.as_constant()?);
        let (mut index, mut scale) = (index, scale);
        while let Some(&(base, factor)) = self.scope.borrow().scaled.get(&index) {
            index = base;
            scale = scale.checked_mul(factor)?;
        }
        self.node(index)?;
        let term = |offset: i64| Expr {
            base: Some(index),
            scale,
            offset,
        };
        let result = Fact::InArray {
            instance: *instance,
            min: term(low),
            max: term(high),
            nullable: false,
        };
        trace!("index: {pointer:?} + {scale} * v{index} -> {result:?}");
        Some(result)
    }

    fn check_address(&self, fact: &Fact, size: u32) -> PccResult<Option<(ir::MemoryType, u64)>> {
        trace!("check_address: fact {:?} size {}", fact, size);
        match fact {
            Fact::Mem {
                ty,
                min_offset,
                max_offset,
                nullable: false,
            } => {
                let end_offset: u64 = max_offset
                    .checked_add(u64::from(size))
                    .ok_or(PccError::Overflow)?;
                let exact = (min_offset == max_offset).then_some((*ty, *min_offset));
                match &self.function.memory_types[*ty] {
                    ir::MemoryTypeData::Struct { size, .. }
                    | ir::MemoryTypeData::Memory { size } => {
                        ensure!(end_offset <= *size, OutOfBounds);
                        Ok(exact)
                    }
                    ir::MemoryTypeData::Empty => bail!(OutOfBounds),
                }
            }
            Fact::InArray {
                instance,
                min,
                max,
                nullable: false,
            } => {
                let layout = self.layout_of(*instance);
                if self.within_header(min, max, size, &layout) {
                    return Ok(None);
                }
                ensure!(self.at_least(min, layout.header), OutOfBounds);
                self.check_payload(max, size, &layout, self.length(*instance))?;
                Ok(None)
            }
            _ => bail!(OutOfBounds),
        }
    }

    fn element_at(&self, fact: &Fact, access_ty: ir::Type) -> Option<Fact> {
        let Fact::InArray { instance, min, max, .. } = fact else {
            return None;
        };
        let layout = self.layout_of(*instance);
        let element = layout.element()?;
        let start = i128::from(min.offset) - i128::from(layout.header);
        let aligned = min == max
            && start >= 0
            && min.base.is_none_or(|_| min.scale == layout.stride)
            && start.rem_euclid(i128::from(layout.stride)) == 0
            && access_ty.bytes() == u32::from(self.pointer_width / 8);
        aligned.then_some(Fact::ArrayPointer { layout: element, offset: 0, nullable: false, counted: None })
    }

    fn within_header(&self, min: &Expr, max: &Expr, size: u32, layout: &ArrayLayout) -> bool {
        let (Some(first), Some(last)) = (min.as_constant(), max.as_constant()) else {
            return false;
        };
        let end = u64::try_from(last).ok().and_then(|last| last.checked_add(u64::from(size)));
        first >= 0 && end.is_some_and(|end| end <= layout.header)
    }

    fn at_least(&self, expr: &Expr, bound: u64) -> bool {
        let need = i128::from(bound) - i128::from(expr.offset);
        let Some(reg) = expr.base else {
            return need <= 0;
        };
        let least = -(-need).div_euclid(i128::from(expr.scale));
        match (self.node(reg), i64::try_from(-least)) {
            (Some(node), Ok(c)) => self.holds(Node::Zero, node, c),
            _ => false,
        }
    }

    fn check_payload(&self, last: &Expr, size: u32, layout: &ArrayLayout, length: Node) -> PccResult<()> {
        let stride = i128::from(layout.stride);
        let slack = i128::from(layout.header) - i128::from(last.offset) - i128::from(size);
        let fits = match last.base {
            None => {
                let least = -slack.div_euclid(stride);
                i64::try_from(-least).is_ok_and(|c| self.holds(Node::Zero, length, c))
            }
            Some(reg) if i128::from(last.scale) == stride => {
                match (self.node(reg), i64::try_from(slack.div_euclid(stride))) {
                    (Some(index), Ok(c)) => self.holds(index, length, c),
                    _ => false,
                }
            }
            Some(_) => false,
        };
        ensure!(fits, OutOfBounds);
        Ok(())
    }

    /// The field an exact address reaches.
    pub fn struct_field<'b>(
        &'b self,
        fact: &Fact,
        access_ty: ir::Type,
    ) -> PccResult<Option<&'b ir::MemoryTypeField>> {
        let (ty, offset) = match self.check_address(fact, access_ty.bytes())? {
            Some((ty, offset)) => (ty, offset),
            None => return Ok(None),
        };

        if let ir::MemoryTypeData::Struct { fields, .. } = &self.function.memory_types[ty] {
            let field = fields
                .iter()
                .find(|field| field.offset == offset)
                .ok_or(PccError::InvalidFieldOffset)?;
            if field.ty != access_ty {
                bail!(BadFieldType);
            }
            Ok(Some(field))
        } else {
            Ok(None)
        }
    }

    /// Checks a load and gives the field's fact.
    pub fn load(&self, fact: &Fact, access_ty: ir::Type) -> PccResult<Option<Fact>> {
        if let Some(field) = self.struct_field(fact, access_ty)? {
            return Ok(field.fact().cloned());
        }
        Ok(self.element_at(fact, access_ty))
    }

    /// Checks a store.
    pub fn store(
        &self,
        fact: &Fact,
        access_ty: ir::Type,
        data_fact: Option<&Fact>,
    ) -> PccResult<()> {
        if let Fact::InArray { instance, min, max, .. } = fact {
            self.check_address(fact, access_ty.bytes())?;
            let layout = self.layout_of(*instance);
            ensure!(!self.within_header(min, max, access_ty.bytes(), &layout), WriteToReadOnlyField);
            if layout.elements != Elements::Values {
                let element = self.element_at(fact, access_ty).ok_or(PccError::InvalidStoredFact)?;
                ensure!(self.subsumes_fact_optionals(data_fact, Some(&element)), InvalidStoredFact);
            }
            return Ok(());
        }
        if let Some(field) = self.struct_field(fact, access_ty)? {
            if field.readonly {
                bail!(WriteToReadOnlyField);
            }
            if !self.subsumes_fact_optionals(data_fact, field.fact()) {
                bail!(InvalidStoredFact);
            }
        }
        Ok(())
    }
}

fn max_value_for_width(bits: u16) -> u64 {
    assert!(bits <= 64);
    if bits == 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    }
}

fn stated_facts_are_axioms_or_claims(f: &ir::Function) -> PccResult<()> {
    let entry = f.layout.entry_block().ok_or(PccError::UnsupportedFact)?;
    for (value, fact) in f.dfg.facts.iter() {
        let Some(fact) = fact else { continue };
        ensure!(fact.is_statable() && !matches!(fact, Fact::ArrayPointer { .. }), UnsupportedFact);
        let value = f.dfg.resolve_aliases(value);
        match f.dfg.value_def(value) {
            ir::ValueDef::Param(block, index) if block == entry => {
                ensure!(f.signature.params[index].fact.is_none(), UnsupportedFact)
            }
            ir::ValueDef::Param(..) => {}
            ir::ValueDef::Result(inst, _) => {
                let opcode = f.dfg.insts[inst].opcode();
                let axiomatic = matches!(opcode, ir::Opcode::StackAddr | ir::Opcode::SymbolValue);
                ensure!(!opcode.is_call() && !axiomatic, UnsupportedFact)
            }
            ir::ValueDef::Union(..) => {}
        }
    }
    let fields = f.memory_types.values().flat_map(|data| match data {
        ir::MemoryTypeData::Struct { fields, .. } => fields.as_slice(),
        _ => &[],
    });
    ensure!(fields.filter_map(|field| field.fact()).all(Fact::is_statable), UnsupportedFact);
    ensure!(f.global_value_facts.values().flatten().all(Fact::is_statable), UnsupportedFact);
    let counted = |fact: &Fact| matches!(fact, Fact::ArrayPointer { counted: Some(_), .. });
    let own = f.signature.params.iter().chain(&f.signature.returns).filter_map(|param| param.fact.as_ref());
    ensure!(own.clone().all(|fact| fact.is_statable() && !counted(fact)), UnsupportedFact);
    let called = f.dfg.signatures.values().flat_map(|sig| sig.params.iter().chain(&sig.returns)).filter_map(|param| param.fact.as_ref());
    ensure!(called.clone().all(|fact| fact.is_statable() && !matches!(fact, Fact::Mem { .. })), UnsupportedFact);
    let passed = f.dfg.signatures.values().flat_map(|sig| sig.params.iter()).filter_map(|param| param.fact.as_ref());
    ensure!(!passed.clone().any(counted), UnsupportedFact);
    Ok(())
}

/// Checks a function's facts over its final VCode.
pub fn check_vcode_facts<B: LowerBackend + TargetIsa>(
    f: &ir::Function,
    vcode: &mut VCode<B::MInst>,
    backend: &B,
) -> PccResult<()> {
    stated_facts_are_axioms_or_claims(f)?;
    let pointer_width = backend.triple().pointer_width().unwrap().bits().into();
    let (idom, rank) = immediate_dominators(vcode);
    let stated = vcode.facts_snapshot();
    let mut candidates = Candidates::default();
    loop {
        vcode.restore_facts(&stated);
        candidates.changed = false;
        let ctx = FactContext::over_registers(f, pointer_width, vcode.num_vregs());
        let outcome = walk(&ctx, vcode, backend, &idom, &rank, &mut candidates);
        if !candidates.changed {
            return outcome;
        }
    }
}

fn walk<B: LowerBackend + TargetIsa>(
    ctx: &FactContext,
    vcode: &mut VCode<B::MInst>,
    backend: &B,
    idom: &[Option<BlockIndex>],
    rank: &[usize],
    candidates: &mut Candidates,
) -> PccResult<()> {
    let mut children: Vec<Vec<BlockIndex>> = vec![Vec::new(); vcode.num_blocks()];
    for (block, dominator) in idom.iter().enumerate() {
        if let Some(dominator) = *dominator
            && dominator.index() != block
        {
            children[dominator.index()].push(BlockIndex::new(block));
        }
    }
    for siblings in &mut children {
        siblings.sort_by_key(|block| core::cmp::Reverse(rank[block.index()]));
    }
    let mut block_of: crate::FxHashMap<u32, BlockIndex> = Default::default();
    for block in (0..vcode.num_blocks()).map(BlockIndex::new) {
        for param in vcode.block_params(block) {
            block_of.insert(param.vreg() as u32, block);
        }
    }
    let loops = natural_loops(vcode, idom);
    enum Step {
        Enter(BlockIndex),
        Settle(BlockIndex, Mark, usize),
        Leave(Mark),
    }
    let mut edges = crate::FxHashMap::default();
    let mut seen = vec![false; vcode.num_blocks()];
    let mut steps = vec![Step::Enter(vcode.entry_block())];
    let mut first_error = None;
    let enter_body = |steps: &mut Vec<Step>, block: BlockIndex, mark: Mark, logged: usize| {
        let Some(body) = &loops[block.index()] else {
            for &child in children[block.index()].iter().rev() {
                steps.push(Step::Enter(child));
            }
            return;
        };
        for &child in children[block.index()].iter().rev().filter(|child| !body.contains(&child.index())) {
            steps.push(Step::Enter(child));
        }
        steps.push(Step::Settle(block, mark, logged));
        for &child in children[block.index()].iter().rev().filter(|child| body.contains(&child.index())) {
            steps.push(Step::Enter(child));
        }
    };
    while let Some(step) = steps.pop() {
        match step {
            Step::Leave(mark) => ctx.restore(mark),
            Step::Settle(block, mark, logged) => {
                let body = loops[block.index()].as_ref().expect("a settled block heads a loop");
                let moved = candidates.moved[logged..].iter().any(|param| block_of.get(param).is_some_and(|home| body.contains(&home.index())));
                if !moved {
                    continue;
                }
                candidates.moved.truncate(logged);
                ctx.restore(mark);
                if let Err(e) = check_block(ctx, vcode, backend, block, idom, &mut edges, candidates) {
                    first_error.get_or_insert(e);
                }
                let settle_from = candidates.moved.len();
                steps.push(Step::Settle(block, mark, settle_from));
                for &child in children[block.index()].iter().rev().filter(|child| body.contains(&child.index())) {
                    steps.push(Step::Enter(child));
                }
            }
            Step::Enter(block) => {
                seen[block.index()] = true;
                let mark = ctx.mark();
                let logged = candidates.moved.len();
                steps.push(Step::Leave(mark));
                if let Err(e) = check_block(ctx, vcode, backend, block, idom, &mut edges, candidates) {
                    log::info!("Error checking block {block:?}");
                    first_error.get_or_insert(e);
                }
                enter_body(&mut steps, block, mark, logged);
            }
        }
    }
    ensure!(seen.iter().all(|&entered| entered), UnsupportedFact);
    match first_error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn immediate_dominators<I: crate::machinst::VCodeInst>(vcode: &VCode<I>) -> (Vec<Option<BlockIndex>>, Vec<usize>) {
    let count = vcode.num_blocks();
    let entry = vcode.entry_block();
    let mut postorder = Vec::with_capacity(count);
    let mut seen = vec![false; count];
    let mut stack = vec![(entry, 0usize)];
    seen[entry.index()] = true;
    while let Some((block, next)) = stack.pop() {
        let succs = vcode.block_succs(block);
        if let Some(&succ) = succs.get(next) {
            stack.push((block, next + 1));
            if !seen[succ.index()] {
                seen[succ.index()] = true;
                stack.push((succ, 0));
            }
        } else {
            postorder.push(block);
        }
    }
    let mut rank = vec![usize::MAX; count];
    for (position, block) in postorder.iter().enumerate() {
        rank[block.index()] = position;
    }
    let mut idom: Vec<Option<BlockIndex>> = vec![None; count];
    idom[entry.index()] = Some(entry);
    let intersect = |idom: &[Option<BlockIndex>], mut a: BlockIndex, mut b: BlockIndex| {
        while a != b {
            while rank[a.index()] < rank[b.index()] {
                a = idom[a.index()].expect("a processed block has a dominator");
            }
            while rank[b.index()] < rank[a.index()] {
                b = idom[b.index()].expect("a processed block has a dominator");
            }
        }
        a
    };
    let mut changed = true;
    while changed {
        changed = false;
        for &block in postorder.iter().rev() {
            if block == entry {
                continue;
            }
            let mut chosen: Option<BlockIndex> = None;
            for &pred in vcode.block_preds(block) {
                if idom[pred.index()].is_none() {
                    continue;
                }
                chosen = Some(match chosen {
                    None => pred,
                    Some(current) => intersect(&idom, pred, current),
                });
            }
            if chosen.is_some() && idom[block.index()] != chosen {
                idom[block.index()] = chosen;
                changed = true;
            }
        }
    }
    (idom, rank)
}

fn define_register<I: crate::machinst::VCodeInst>(
    ctx: &FactContext,
    vcode: &mut VCode<I>,
    vreg: VReg,
    assumed: &[Bound],
) -> PccResult<()> {
    let reg = vreg.vreg() as u32;
    if let Some(started) = ctx.define(vcode.vreg_fact(vreg), reg, assumed)? {
        vcode.set_vreg_fact(vreg, started);
    }
    Ok(())
}

fn check_demands<I: crate::machinst::VCodeInst>(ctx: &FactContext, vcode: &VCode<I>, inst: crate::machinst::InsnIndex) -> PccResult<()> {
    let demands = vcode[inst].demands();
    let none = crate::FxHashMap::default();
    for (reg, owed) in &demands {
        let Some(reg) = reg.to_virtual_reg() else { bail!(ContractUnmet) };
        let held = vcode.vreg_fact(reg.into());
        let proved = || {
            FactContext::bounds(owed, Node::Reg(reg.index() as u32), &none).is_some_and(|bounds| bounds.iter().all(|&(x, y, c)| ctx.holds(x, y, c)))
        };
        ensure!(ctx.subsumes_fact_optionals(held, Some(owed)) || proved(), ContractUnmet);
    }
    if vcode[inst].is_term() == crate::machinst::MachTerminator::Ret {
        let owed = ctx.function.signature.returns.iter().filter(|ret| ret.fact.is_some()).count();
        ensure!(demands.len() == owed, ContractUnmet);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn check_block<B: LowerBackend + TargetIsa>(
    ctx: &FactContext,
    vcode: &mut VCode<B::MInst>,
    backend: &B,
    block: BlockIndex,
    idom: &[Option<BlockIndex>],
    edges: &mut crate::FxHashMap<(BlockIndex, BlockIndex), Condition>,
    candidates: &mut Candidates,
) -> PccResult<()> {
    if let [pred] = *vcode.block_preds(block)
        && idom[block.index()] == Some(pred)
        && let Some(condition) = edges.get(&(pred, block))
    {
        ctx.refine(*condition);
    }
    ctx.enter(block);
    if !ctx.consistent() {
        return Ok(());
    }
    for param in vcode.block_params(block).to_vec() {
        let reg = param.vreg() as u32;
        if vcode.vreg_fact(param).is_none()
            && let Some(fact) = candidates.fact(reg)
        {
            vcode.set_vreg_fact(param, fact);
        }
        let assumed = candidates.assumed(reg);
        define_register(ctx, vcode, param, &assumed)?;
        if candidates.whole(reg) {
            ctx.set_whole(reg);
        }
    }
    let mut flow_state = B::FactFlowState::default();
    let mut first_error = None;
    for inst in vcode.block_insns(block).iter() {
        if !ctx.consistent() {
            break;
        }
        let checked = check_demands(ctx, vcode, inst).and_then(|()| backend.check_fact(ctx, vcode, inst, &mut flow_state));
        if let Err(e) = checked {
            log::info!("Error checking instruction: {:?}", vcode[inst]);
            first_error.get_or_insert(e);
        }
        let defs: Vec<VReg> = vcode
            .inst_operands(inst)
            .iter()
            .filter(|operand| operand.kind() == regalloc2::OperandKind::Def)
            .map(|operand| operand.vreg())
            .collect();
        let loaded_length = ctx.scope.borrow_mut().loaded_length.take();
        let loaded_capacity = ctx.scope.borrow_mut().loaded_capacity.take();
        let arguments = vcode[inst].call_arguments();
        for def in defs {
            let argument = |k: u8| arguments.get(usize::from(k)).and_then(|reg| reg.to_virtual_reg()).map(|reg| reg.index() as u32);
            let counted = match vcode.vreg_fact(def) {
                Some(Fact::ArrayPointer { counted: Some(counted), .. }) => {
                    let k = match counted {
                        Counted::Argument(k) | Counted::ArrayAt(k) | Counted::Grown(k) => *k,
                    };
                    let promised = argument(k).map(|reg| (reg, *counted));
                    if let Some(promised) = promised {
                        ctx.scope.borrow_mut().promised.insert(def.vreg() as u32, promised);
                    }
                    promised
                }
                _ => ctx.scope.borrow().promised.get(&(def.vreg() as u32)).copied(),
            };
            define_register(ctx, vcode, def, &[])?;
            if let Some((reg, instance, added)) = loaded_length
                && reg == def.vreg() as u32
            {
                ctx.equate_length(reg, instance, added);
            }
            if let Some((reg, instance)) = loaded_capacity
                && reg == def.vreg() as u32
            {
                ctx.equate_capacity(reg, instance);
            }
            match (counted, vcode.vreg_fact(def)) {
                (Some((argument, Counted::Argument(_))), Some(Fact::InArray { instance, .. })) => ctx.equate_length(argument, *instance, 0),
                (Some((argument, counted)), Some(Fact::InArray { instance, .. })) => {
                    if let Some(other) = instance_of(vcode, argument) {
                        ctx.equate_lengths(*instance, other);
                    }
                    if matches!(counted, Counted::Grown(_)) {
                        ctx.grown(*instance);
                    }
                }
                _ => {}
            }
        }
        if vcode.is_branch(inst) {
            let branch = ctx.scope.borrow_mut().branch.take();
            for (succ_index, &succ) in vcode.block_succs(block).to_vec().iter().enumerate() {
                let condition = branch.and_then(|(taken, not_taken, condition)| {
                    match (taken == succ, not_taken == succ) {
                        (true, false) => Some(condition),
                        (false, true) => Some(condition.negated()),
                        _ => None,
                    }
                });
                if let Some(condition) = condition {
                    edges.insert((block, succ), condition);
                }
                let header = vcode.block_preds(succ).iter().any(|&pred| dominates(idom, succ, pred));
                let arguments = check_arguments(ctx, vcode, block, inst, succ_index, succ, condition, header, candidates);
                if let Err(e) = arguments {
                    first_error.get_or_insert(e);
                }
            }
        }
    }
    match first_error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

fn substituted(bound: Bound, passed: &crate::FxHashMap<u32, u32>, instance_of: &dyn Fn(u32) -> Option<u32>) -> Option<Bound> {
    let map = |node: Node| match node {
        Node::Reg(reg) => Some(Node::Reg(passed.get(&reg).copied().unwrap_or(reg))),
        Node::Float(reg) => Some(Node::Float(passed.get(&reg).copied().unwrap_or(reg))),
        Node::LengthOf(reg) => match passed.get(&reg) {
            Some(&arg) => instance_of(arg).map(Node::Length),
            None => Some(Node::LengthOf(reg)),
        },
        Node::CapacityOf(reg) => match passed.get(&reg) {
            Some(&arg) => instance_of(arg).map(Node::Capacity),
            None => Some(Node::CapacityOf(reg)),
        },
        other => Some(other),
    };
    let (x, y, c) = bound;
    Some((map(x)?, map(y)?, c))
}

fn instance_of<I: crate::machinst::VCodeInst>(vcode: &VCode<I>, reg: u32) -> Option<u32> {
    match vcode.vreg_fact(VReg::new(reg as usize, regalloc2::RegClass::Int)) {
        Some(Fact::InArray { instance, .. }) => Some(*instance),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn natural_loops<I: crate::machinst::VCodeInst>(vcode: &VCode<I>, idom: &[Option<BlockIndex>]) -> Vec<Option<crate::FxHashSet<usize>>> {
    (0..vcode.num_blocks())
        .map(BlockIndex::new)
        .map(|header| {
            let latches: Vec<BlockIndex> = vcode.block_preds(header).iter().copied().filter(|&pred| dominates(idom, header, pred)).collect();
            if latches.is_empty() {
                return None;
            }
            let mut body: crate::FxHashSet<usize> = [header.index()].into_iter().collect();
            let mut pending = latches;
            while let Some(block) = pending.pop() {
                if body.insert(block.index()) {
                    pending.extend(vcode.block_preds(block).iter().copied());
                }
            }
            Some(body)
        })
        .collect()
}

fn dominates(idom: &[Option<BlockIndex>], dominator: BlockIndex, block: BlockIndex) -> bool {
    let mut at = block;
    loop {
        if at == dominator {
            return true;
        }
        match idom[at.index()] {
            Some(above) if above != at => at = above,
            _ => return false,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn check_arguments<I: crate::machinst::VCodeInst>(
    ctx: &FactContext,
    vcode: &VCode<I>,
    block: BlockIndex,
    inst: crate::machinst::InsnIndex,
    succ_index: usize,
    succ: BlockIndex,
    condition: Option<Condition>,
    header: bool,
    candidates: &mut Candidates,
) -> PccResult<()> {
    let args = vcode.branch_blockparams(block, inst, succ_index);
    let params = vcode.block_params(succ);
    let passed: crate::FxHashMap<u32, u32> = params
        .iter()
        .zip(args)
        .map(|(param, arg)| (param.vreg() as u32, arg.vreg() as u32))
        .collect();
    let received: crate::FxHashMap<u32, u32> = passed.iter().map(|(&param, &arg)| (arg, param)).collect();
    let mark = ctx.mark();
    if let Some(condition) = condition {
        ctx.refine(condition);
    }
    if !ctx.consistent() {
        ctx.restore(mark);
        return Ok(());
    }
    let mut result = Ok(());
    for (&arg_vreg, &param_vreg) in args.iter().zip(params) {
        let (arg, param) = (arg_vreg.vreg() as u32, param_vreg.vreg() as u32);
        for bound in candidates.assumed(param) {
            match substituted(bound, &passed, &|reg| instance_of(vcode, reg).map(|instance| ctx.current(instance))) {
                Some((x, y, c)) if ctx.holds_within(x, y, c, NEARBY) => {}
                _ => candidates.reject(param, bound),
            }
        }
        if arg_vreg.class() == regalloc2::RegClass::Float {
            match (candidates.whole(param), ctx.whole(arg)) {
                (true, false) => candidates.reject_whole(param),
                (false, true) => candidates.offer_whole(param),
                _ => {}
            }
        }
        let explicit: Vec<Bound> = ctx.scope.borrow().differences.bounds.clone();
        let passed_instance = instance_of(vcode, arg).map(|instance| ctx.current(instance));
        let (own_node, this_node) = match arg_vreg.class() {
            regalloc2::RegClass::Float => (Node::Float(arg), Node::Float(param)),
            _ => (Node::Reg(arg), Node::Reg(param)),
        };
        let mine = |node: Node| node == own_node || matches!(node, Node::Length(instance) | Node::Capacity(instance) if passed_instance == Some(instance));
        for (x, y, c) in explicit.iter().copied() {
            let (this, other) = match (x, y) {
                (own, other) | (other, own) if mine(own) && !mine(other) => {
                    let this = match own {
                        Node::Length(_) => Node::LengthOf(param),
                        Node::Capacity(_) => Node::CapacityOf(param),
                        _ => this_node,
                    };
                    (this, other)
                }
                _ => continue,
            };
            if !ctx.known(other) || (matches!(this, Node::CapacityOf(_)) && other == Node::Zero) {
                continue;
            }
            let (other, above) = match other {
                Node::Float(r) if r == param => continue,
                Node::Reg(r) => match received.get(&r) {
                    Some(&p) if p == param => continue,
                    Some(&p) => (Node::Reg(p), 0),
                    None if params.iter().any(|p| p.vreg() as u32 == r) => {
                        let beyond = ctx.scope.borrow().differences.adjacent(Node::Reg(r), mine(x));
                        for (z, c2) in beyond {
                            let moving = matches!(z, Node::Reg(zr) if received.contains_key(&zr) || params.iter().any(|p| p.vreg() as u32 == zr));
                            if moving || !ctx.known(z) {
                                continue;
                            }
                            let Some(total) = c.checked_add(c2) else { continue };
                            candidates.offer(param, if mine(x) { (this, z, total) } else { (z, this, total) });
                        }
                        continue;
                    }
                    None => match ctx.equal_before(r, ctx.entered(succ)) {
                        Some((z, a)) => (Node::Reg(z), a),
                        None => (Node::Reg(r), 0),
                    },
                },
                Node::Float(r) => match received.get(&r) {
                    Some(&p) if p == param => continue,
                    Some(&p) => (Node::Float(p), 0),
                    None => match ctx.float_equal_before(r, ctx.entered(succ)) {
                        Some(bits) => (Node::FloatConst(bits), 0),
                        None => (Node::Float(r), 0),
                    },
                },
                Node::Length(instance) | Node::Capacity(instance) => {
                    let rooted = args
                        .iter()
                        .map(|a| a.vreg() as u32)
                        .find(|&a| instance_of(vcode, a).map(|instance| ctx.current(instance)) == Some(instance));
                    match (rooted.and_then(|a| received.get(&a)), other) {
                        (Some(&p), Node::Length(_)) => (Node::LengthOf(p), 0),
                        (Some(&p), _) => (Node::CapacityOf(p), 0),
                        (None, _) => {
                            let direct = ctx.scope.borrow().differences.adjacent(other, mine(x)).into_iter().find(|&(node, _)| node == Node::Zero);
                            match direct {
                                Some((_, k)) if mine(x) => (Node::Zero, k.checked_neg().unwrap_or(i64::MAX)),
                                Some((_, t)) => (Node::Zero, t),
                                None => continue,
                            }
                        }
                    }
                }
                other => (other, 0),
            };
            let bound = if mine(x) {
                c.checked_sub(above).map(|c| (this, other, c))
            } else {
                c.checked_add(above).map(|c| (other, this, c))
            };
            let Some(bound) = bound else { continue };
            candidates.offer(param, bound);
        }
        if let Some(instance) = passed_instance
            && let Some(room) = ctx.scope.borrow().differences.tightest_within(Node::Length(instance), Node::Capacity(instance), NEARBY / 32)
            && room < 0
        {
            candidates.offer(param, (Node::LengthOf(param), Node::CapacityOf(param), room));
        }
        let pointer = vcode.vreg_fact(arg_vreg).is_some_and(|fact| matches!(fact, Fact::InArray { .. } | Fact::Mem { .. }));
        if header && !pointer && !params.iter().any(|p| p.vreg() as u32 == arg) {
            candidates.offer(param, (this_node, own_node, 0));
            candidates.offer(param, (own_node, this_node, 0));
        }
        let arg_fact = vcode.vreg_fact(arg_vreg).cloned();
        let offered = match &arg_fact {
            Some(Fact::InArray {
                instance,
                min,
                max,
                nullable: false,
            }) => match (min.as_constant(), max.as_constant()) {
                (Some(low), Some(high)) if low == high => {
                    Some(Fact::ArrayPointer { layout: ctx.layout_of(*instance), offset: low, nullable: false, counted: None })
                }
                _ => None,
            },
            _ => None,
        };
        if candidates.fact(param).is_some() {
            match offered {
                Some(offered) => candidates.offer_fact(param, offered),
                None => candidates.reject_fact(param),
            }
            continue;
        }
        let Some(param_fact) = vcode.vreg_fact(param_vreg).cloned() else {
            if let Some(offered) = offered {
                candidates.offer_fact(param, offered);
            }
            continue;
        };
        let proved = || {
            FactContext::bounds(&param_fact, Node::Reg(arg), &passed)
                .is_some_and(|bounds| bounds.iter().all(|&(x, y, c)| ctx.holds(x, y, c)))
        };
        let holds = match param_fact {
            Fact::DynamicRange { .. } => proved(),
            Fact::Range { .. } => ctx.subsumes_fact_optionals(arg_fact.as_ref(), Some(&param_fact)) || proved(),
            _ => !FactContext::mentions(&param_fact, &passed) && ctx.subsumes_fact_optionals(arg_fact.as_ref(), Some(&param_fact)),
        };
        if !holds {
            result = Err(PccError::UnsupportedBlockparam);
            break;
        }
    }
    if result.is_ok() {
        let whole: Vec<(u32, u32)> = args
            .iter()
            .zip(params)
            .filter(|(arg, _)| arg.class() == regalloc2::RegClass::Int && !vcode.vreg_fact(**arg).is_some_and(|fact| matches!(fact, Fact::InArray { .. } | Fact::Mem { .. })))
            .map(|(arg, param)| (arg.vreg() as u32, param.vreg() as u32))
            .collect();
        for &(arg, param) in &whole {
            for &(other_arg, other_param) in &whole {
                if other_arg == arg {
                    continue;
                }
                let apart = ctx.scope.borrow().differences.tightest_within(Node::Reg(arg), Node::Reg(other_arg), NEARBY / 4);
                if let Some(c) = apart {
                    candidates.offer(param, (Node::Reg(param), Node::Reg(other_param), c));
                }
            }
        }
    }
    ctx.restore(mark);
    result
}
