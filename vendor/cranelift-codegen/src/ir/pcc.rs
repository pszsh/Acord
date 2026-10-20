//! Proof-carrying code. We attach "facts" to values and then check
//! that they remain true after compilation.
//!
//! A few key design principle of this approach are:
//!
//! - The producer of the IR provides the axioms. All "ground truth",
//!   such as what memory is accessible -- is meant to come by way of
//!   facts on the function arguments and global values. In some
//!   sense, all we are doing here is validating the "internal
//!   consistency" of the facts that are provided on values, and the
//!   actions performed on those values.
//!
//! - We do not derive and forward-propagate facts eagerly. Rather,
//!   the producer needs to provide breadcrumbs -- a "proof witness"
//!   of sorts -- to allow the checking to complete. That means that
//!   as an address is computed, or pointer chains are dereferenced,
//!   each intermediate value will likely have some fact attached.
//!
//!   This does create more verbose IR, but a significant positive
//!   benefit is that it avoids unnecessary work: we do not build up a
//!   knowledge base that effectively encodes the integer ranges of
//!   many or most values in the program. Rather, we only check
//!   specifically the memory-access sequences. In practice, each such
//!   sequence is likely to be a carefully-controlled sequence of IR
//!   operations from, e.g., a sandboxing compiler (such as
//!   Wasmtime) so adding annotations here to communicate
//!   intent (ranges, bounds-checks, and the like) is no problem.
//!
//! Facts are attached to SSA values in CLIF, and are maintained
//! through optimizations and through lowering. They are thus also
//! present on VRegs in the VCode. In theory, facts could be checked
//! at either level, though in practice it is most useful to check
//! them at the VCode level if the goal is an end-to-end verification
//! of certain properties (e.g., memory sandboxing).
//!
//! Checking facts entails visiting each instruction that defines a
//! value with a fact, and checking the result's fact against the
//! facts on arguments and the operand. For VCode, this is
//! fundamentally a question of the target ISA's semantics, so we call
//! into the `LowerBackend` for this. Note that during checking there
//! is also limited forward propagation / inference, but only within
//! an instruction: for example, an addressing mode commonly can
//! include an addition, multiplication/shift, or extend operation,
//! and there is no way to attach facts to the intermediate values
//! "inside" the instruction, so instead the backend can use
//! `FactContext::add()` and friends to forward-propagate facts.
//!
//! TODO:
//!
//! Deployment:
//! - Add to fuzzing
//! - Turn on during wasm spec-tests
//!
//! More checks:
//! - Check that facts on `vmctx` GVs are subsumed by the actual facts
//!   on the vmctx arg in block0 (function arg).
//!
//! Generality:
//! - facts on outputs (in func signature)?
//! - Implement checking at the CLIF level as well.
//! - Check instructions that can trap as well?
//!
//! Nicer errors:
//! - attach instruction index or some other identifier to errors
//!
//! Text format cleanup:
//! - make the bitwidth on `max` facts optional in the CLIF text
//!   format?
//! - make offset in `mem` fact optional in the text format?
//!
//! Bikeshed colors (syntax):
//! - Put fact bang-annotations after types?
//!   `v0: i64 ! fact(..)` vs. `v0 ! fact(..): i64`

use crate::ir;
use crate::ir::types::*;
use crate::isa::TargetIsa;
use crate::machinst::{BlockIndex, LowerBackend, VCode};
use crate::trace;
use core::fmt;
use crate::ir::condcodes::CondCode;
use alloc::vec;
use alloc::vec::Vec;
use regalloc2::Function as _;
use regalloc2::VReg;

#[cfg(feature = "enable-serde")]
use serde_derive::{Deserialize, Serialize};

/// The result of checking proof-carrying-code facts.
pub type PccResult<T> = core::result::Result<T, PccError>;

/// An error or inconsistency discovered when checking proof-carrying
/// code.
#[derive(Debug, Clone)]
pub enum PccError {
    /// An operation wraps around, invalidating the stated value
    /// range.
    Overflow,
    /// An input to an operator that produces a fact-annotated value
    /// does not have a fact describing it, and one is needed.
    MissingFact,
    /// A derivation of an output fact is unsupported (incorrect or
    /// not derivable).
    UnsupportedFact,
    /// A block parameter claims a fact that one of its predecessors
    /// does not support.
    UnsupportedBlockparam,
    /// A memory access is out of bounds.
    OutOfBounds,
    /// Proof-carrying-code checking is not implemented for a
    /// particular compiler backend.
    UnimplementedBackend,
    /// Proof-carrying-code checking is not implemented for a
    /// particular instruction that instruction-selection chose. This
    /// is an internal compiler error.
    UnimplementedInst,
    /// Access to an invalid or undefined field offset in a struct.
    InvalidFieldOffset,
    /// Access to a field via the wrong type.
    BadFieldType,
    /// Store to a read-only field.
    WriteToReadOnlyField,
    /// Store of data to a field with a fact that does not subsume the
    /// field's fact.
    InvalidStoredFact,
}

/// A fact on a value.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[cfg_attr(feature = "enable-serde", derive(Serialize, Deserialize))]
pub enum Fact {
    /// A bitslice of a value (up to a bitwidth) is within the given
    /// integer range.
    ///
    /// The slicing behavior is needed because this fact can describe
    /// both an SSA `Value`, whose entire value is well-defined, and a
    /// `VReg` in VCode, whose bits beyond the type stored in that
    /// register are don't-care (undefined).
    Range {
        /// The bitwidth of bits we care about, from the LSB upward.
        bit_width: u16,
        /// The minimum value that the bitslice can take
        /// (inclusive). The range is unsigned: the specified bits of
        /// the actual value will be greater than or equal to this
        /// value, as evaluated by an unsigned integer comparison.
        min: u64,
        /// The maximum value that the bitslice can take
        /// (inclusive). The range is unsigned: the specified bits of
        /// the actual value will be less than or equal to this value,
        /// as evaluated by an unsigned integer comparison.
        max: u64,
    },

    /// A signed value between two bounds, each a constant or a value
    /// plus a constant, inclusive.
    DynamicRange {
        /// The bitwidth of the value, which must be 64.
        bit_width: u16,
        /// The lower bound, inclusive.
        min: Expr,
        /// The upper bound, inclusive.
        max: Expr,
    },

    /// A pointer to a memory type.
    Mem {
        /// The memory type.
        ty: ir::MemoryType,
        /// The minimum offset into the memory type, inclusive.
        min_offset: u64,
        /// The maximum offset into the memory type, inclusive.
        max_offset: u64,
        /// This pointer can also be null.
        nullable: bool,
    },

    /// A pointer into a memory type at an offset between two bounds,
    /// inclusive, each a constant or a scaled value plus a constant.
    DynamicMem {
        /// The memory type.
        ty: ir::MemoryType,
        /// The lower bound, inclusive.
        min: Expr,
        /// The upper bound, inclusive.
        max: Expr,
        /// This pointer can also be null.
        nullable: bool,
    },

    /// A "conflict fact": this fact results from merging two other
    /// facts, and it can never be satisfied -- checking any value
    /// against this fact will fail.
    Conflict,
}

/// A bound: `scale * base + offset`, or `offset` alone.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
#[cfg_attr(feature = "enable-serde", derive(Serialize, Deserialize))]
pub struct Expr {
    /// The value the bound is relative to, if any.
    pub base: Option<ir::Value>,
    /// The constant multiplying `base`.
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

    /// A value plus a constant.
    pub fn value(value: ir::Value, offset: i64) -> Self {
        Expr {
            base: Some(value),
            scale: 1,
            offset,
        }
    }

    /// This bound plus a constant.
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
        if lhs.offset >= rhs.offset { lhs.clone() } else { rhs.clone() }
    }

    fn smaller(lhs: &Expr, rhs: &Expr) -> Expr {
        if lhs.offset <= rhs.offset { lhs.clone() } else { rhs.clone() }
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
        write!(f, "{base}")?;
        match self.offset {
            0 => Ok(()),
            offset if offset < 0 => write!(f, "-{:#x}", -i128::from(offset)),
            offset => write!(f, "+{offset:#x}"),
        }
    }
}

impl fmt::Display for Fact {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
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
                let nullable_flag = if *nullable { ", nullable" } else { "" };
                write!(
                    f,
                    "mem({ty}, {min_offset:#x}, {max_offset:#x}{nullable_flag})"
                )
            }
            Fact::DynamicMem {
                ty,
                min,
                max,
                nullable,
            } => {
                let nullable_flag = if *nullable { ", nullable" } else { "" };
                write!(f, "dynamic_mem({ty}, {min}, {max}{nullable_flag})")
            }
            Fact::Conflict => write!(f, "conflict"),
        }
    }
}

impl Fact {
    pub(crate) fn exprs(&self) -> Vec<&Expr> {
        match self {
            Fact::DynamicRange { min, max, .. } | Fact::DynamicMem { min, max, .. } => vec![min, max],
            _ => vec![],
        }
    }

    pub(crate) fn exprs_mut(&mut self) -> Vec<&mut Expr> {
        match self {
            Fact::DynamicRange { min, max, .. } | Fact::DynamicMem { min, max, .. } => vec![min, max],
            _ => vec![],
        }
    }

    /// Create a range fact that specifies a single known constant value.
    pub fn constant(bit_width: u16, value: u64) -> Self {
        debug_assert!(value <= max_value_for_width(bit_width));
        // `min` and `max` are inclusive, so this specifies a range of
        // exactly one value.
        Fact::Range {
            bit_width,
            min: value,
            max: value,
        }
    }

    /// Create a range fact that specifies the maximum range for a
    /// value of the given bit-width.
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

    /// Create a range fact that specifies the maximum range for a
    /// value of the given bit-width, zero-extended into a wider
    /// width.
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

    /// Try to infer a minimal fact for a value of the given IR type.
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

    /// Does this fact "propagate" automatically, i.e., cause
    /// instructions that process it to infer their own output facts?
    /// Not all facts propagate automatically; otherwise, verification
    /// would be much slower.
    pub fn propagates(&self) -> bool {
        match self {
            Fact::Mem { .. } | Fact::DynamicMem { .. } => true,
            _ => false,
        }
    }

    /// Is this a constant value of the given bitwidth? Return it as a
    /// `Some(value)` if so.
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

    /// Is this fact a single-value range with a symbolic Expr?

    /// Merge two facts. We take the *intersection*: that is, we know
    /// both facts to be true, so we can intersect ranges. (This
    /// differs from the usual static analysis approach, where we are
    /// merging multiple possibilities into a generalized / widened
    /// fact. We want to narrow here.)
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
                Fact::DynamicMem {
                    ty: ty_lhs,
                    min: min_lhs,
                    max: max_lhs,
                    nullable: null_lhs,
                },
                Fact::DynamicMem {
                    ty: ty_rhs,
                    min: min_rhs,
                    max: max_rhs,
                    nullable: null_rhs,
                },
            ) if ty_lhs == ty_rhs
                && Expr::comparable(min_lhs, min_rhs)
                && Expr::comparable(max_lhs, max_rhs) =>
            {
                Fact::DynamicMem {
                    ty: *ty_lhs,
                    min: Expr::larger(min_lhs, min_rhs),
                    max: Expr::smaller(max_lhs, max_rhs),
                    nullable: *null_lhs && *null_rhs,
                }
            }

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

/// A node of the difference constraints: zero, or a virtual register.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Node {
    /// The constant zero.
    Zero,
    /// A virtual register, by index.
    Reg(u32),
}

/// Constraints `x - y <= c` on the signed 64-bit values of nodes.
#[derive(Clone, Debug, Default)]
pub struct Differences {
    bounds: Vec<(Node, Node, i64)>,
}

impl Differences {
    /// The number of constraints stated, to restore to.
    pub fn mark(&self) -> usize {
        self.bounds.len()
    }

    /// Drops every constraint stated since `mark`.
    pub fn restore(&mut self, mark: usize) {
        self.bounds.truncate(mark);
    }

    /// States `x - y <= c`.
    pub fn bound(&mut self, x: Node, y: Node, c: i64) {
        self.bounds.push((x, y, c));
    }

    /// Whether the constraints imply `x - y <= c`; a search that meets a
    /// cycle of negative weight implies nothing.
    pub fn holds(&self, x: Node, y: Node, c: i64) -> bool {
        self.distance(y, x).is_some_and(|d| d <= i128::from(c))
    }

    fn distance(&self, from: Node, to: Node) -> Option<i128> {
        let mut nodes = vec![from, to];
        for &(x, y, _) in &self.bounds {
            nodes.push(x);
            nodes.push(y);
        }
        nodes.sort_unstable();
        nodes.dedup();
        let index = |n: Node| nodes.binary_search(&n).expect("every node of a bound is listed");
        let edges: Vec<(usize, usize, i128)> = self
            .bounds
            .iter()
            .map(|&(x, y, c)| (index(y), index(x), i128::from(c)))
            .collect();
        let mut distance: Vec<Option<i128>> = vec![None; nodes.len()];
        distance[index(from)] = Some(0);
        for _ in 0..nodes.len() {
            let mut changed = false;
            for &(source, target, weight) in &edges {
                let Some(reached) = distance[source] else {
                    continue;
                };
                let candidate = reached + weight;
                if distance[target].is_none_or(|known| candidate < known) {
                    distance[target] = Some(candidate);
                    changed = true;
                }
            }
            if !changed {
                return distance[index(to)];
            }
        }
        None
    }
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
        }
    }
}

#[derive(Default)]
struct Scope {
    differences: Differences,
    defined: Vec<u32>,
    in_scope: Vec<bool>,
    nodes: crate::FxHashMap<ir::Value, u32>,
    values: crate::FxHashMap<u32, ir::Value>,
    branch: Option<(BlockIndex, BlockIndex, Condition)>,
    loaded_length: Option<u32>,
    compares: crate::FxHashMap<u32, Vec<Condition>>,
    scaled: crate::FxHashMap<u32, (u32, u32)>,
}

/// A "context" in which we can evaluate and derive facts. This
/// context carries environment/global properties, such as the machine
/// pointer width.
pub struct FactContext<'a> {
    function: &'a ir::Function,
    pointer_width: u16,
    scope: core::cell::RefCell<Scope>,
}

impl<'a> FactContext<'a> {
    /// Create a new "fact context" in which to evaluate facts.
    pub fn new(function: &'a ir::Function, pointer_width: u16) -> Self {
        FactContext {
            function,
            pointer_width,
            scope: Default::default(),
        }
    }

    fn with_symbols(
        function: &'a ir::Function,
        pointer_width: u16,
        symbols: impl Iterator<Item = (ir::Value, u32)>,
        registers: usize,
    ) -> Self {
        let context = FactContext::new(function, pointer_width);
        {
            let mut scope = context.scope.borrow_mut();
            for (value, reg) in symbols {
                scope.nodes.insert(value, reg);
                scope.values.entry(reg).or_insert(value);
            }
            scope.in_scope = vec![false; registers];
        }
        context
    }

    pub(crate) fn symbol(&self, reg: u32) -> Option<ir::Value> {
        let scope = self.scope.borrow();
        let value = *scope.values.get(&reg)?;
        scope.in_scope.get(reg as usize).copied().unwrap_or(false).then_some(value)
    }

    pub(crate) fn node(&self, value: ir::Value) -> Option<Node> {
        let scope = self.scope.borrow();
        let reg = *scope.nodes.get(&value)?;
        scope.in_scope.get(reg as usize).copied().unwrap_or(false).then_some(Node::Reg(reg))
    }

    pub(crate) fn holds(&self, x: Node, y: Node, c: i64) -> bool {
        let scope = self.scope.borrow();
        let known = |node: Node| match node {
            Node::Zero => true,
            Node::Reg(reg) => scope.in_scope.get(reg as usize).copied().unwrap_or(false),
        };
        known(x) && known(y) && scope.differences.holds(x, y, c)
    }

    fn state(&self, x: Node, y: Node, c: i64) {
        self.scope.borrow_mut().differences.bound(x, y, c);
    }

    pub(crate) fn equate(&self, out: u32, input: Option<u32>, k: i64) {
        if k == i64::MIN {
            return;
        }
        let out = Node::Reg(out);
        let input = match input {
            None => Node::Zero,
            Some(reg) => {
                let input = Node::Reg(reg);
                let fits = match k {
                    0 => true,
                    k if k > 0 => self.holds(input, Node::Zero, i64::MAX - k),
                    k => self.holds(Node::Zero, input, k + i64::MAX + 1),
                };
                if !fits {
                    return;
                }
                input
            }
        };
        self.state(out, input, k);
        self.state(input, out, -k);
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

    pub(crate) fn loaded_length(&self, reg: u32) {
        self.scope.borrow_mut().loaded_length = Some(reg);
    }

    pub(crate) fn conditions(&self, reg: u32) -> Option<Vec<Condition>> {
        self.scope.borrow().compares.get(&reg).cloned()
    }

    pub(crate) fn compared(&self, reg: u32, conditions: Vec<Condition>) {
        self.scope.borrow_mut().compares.insert(reg, conditions);
    }

    pub(crate) fn note_load(&self, address: &Fact, access_ty: ir::Type, result: Option<u32>) {
        let (
            Some(reg),
            Fact::Mem {
                ty,
                min_offset,
                max_offset,
                ..
            },
        ) = (result, address)
        else {
            return;
        };
        if let ir::MemoryTypeData::Array { length_offset, .. } = self.function.memory_types[*ty]
            && *min_offset == length_offset
            && *max_offset == length_offset
            && access_ty == I64
        {
            self.loaded_length(reg);
        }
    }

    fn mark(&self) -> (usize, usize) {
        let scope = self.scope.borrow();
        (scope.differences.mark(), scope.defined.len())
    }

    fn restore(&self, bounds: usize, defined: usize) {
        let mut scope = self.scope.borrow_mut();
        scope.differences.restore(bounds);
        while scope.defined.len() > defined {
            let reg = scope.defined.pop().expect("a register was defined past the mark");
            scope.in_scope[reg as usize] = false;
        }
    }

    fn passed_node(&self, value: ir::Value, passed: &crate::FxHashMap<u32, u32>) -> Option<Node> {
        let scope = self.scope.borrow();
        let reg = *scope.nodes.get(&value)?;
        if let Some(&arg) = passed.get(&reg) {
            return Some(Node::Reg(arg));
        }
        scope.in_scope.get(reg as usize).copied().unwrap_or(false).then_some(Node::Reg(reg))
    }

    fn mentions(&self, fact: &Fact, regs: &crate::FxHashMap<u32, u32>) -> bool {
        let scope = self.scope.borrow();
        fact.exprs().into_iter().any(|expr| {
            expr.base
                .and_then(|value| scope.nodes.get(&value))
                .is_some_and(|reg| regs.contains_key(reg))
        })
    }

    fn bounds(
        &self,
        fact: &Fact,
        this: Node,
        passed: &crate::FxHashMap<u32, u32>,
    ) -> Option<Vec<(Node, Node, i64)>> {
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
                    Some(value) if expr.scale == 1 => Some((self.passed_node(value, passed)?, expr.offset)),
                    Some(_) => None,
                };
                let (low, low_offset) = bound(min)?;
                let (high, high_offset) = bound(max)?;
                (low_offset != i64::MIN).then(|| vec![(low, this, -low_offset), (this, high, high_offset)])
            }
            _ => None,
        }
    }

    fn define(&self, fact: Option<&Fact>, reg: u32, length: Option<(u64, u64)>, verify: bool) -> PccResult<()> {
        let this = Node::Reg(reg);
        {
            let mut scope = self.scope.borrow_mut();
            scope.in_scope[reg as usize] = true;
            scope.defined.push(reg);
        }
        self.state(this, Node::Zero, i64::MAX);
        let none = crate::FxHashMap::default();
        if let Some((min, max)) = length {
            let range = Fact::Range {
                bit_width: 64,
                min,
                max,
            };
            for (x, y, c) in self.bounds(&range, this, &none).ok_or(PccError::UnsupportedFact)? {
                self.state(x, y, c);
            }
        }
        match fact {
            Some(fact @ Fact::DynamicRange { .. }) => {
                let bounds = self.bounds(fact, this, &none).ok_or(PccError::UnsupportedFact)?;
                ensure!(!verify || bounds.iter().all(|&(x, y, c)| self.holds(x, y, c)), UnsupportedFact);
                for (x, y, c) in bounds {
                    self.state(x, y, c);
                }
            }
            Some(fact) => {
                for (x, y, c) in self.bounds(fact, this, &none).unwrap_or_default() {
                    self.state(x, y, c);
                }
            }
            None => {}
        }
        Ok(())
    }

    fn operand(&self, operand: Operand) -> Option<(Node, i64)> {
        match operand {
            Operand::Reg(reg) => {
                let scope = self.scope.borrow();
                scope.in_scope.get(reg as usize).copied().unwrap_or(false).then_some((Node::Reg(reg), 0))
            }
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
            Condition::Holds(reg) => {
                for condition in self.conditions(reg).unwrap_or_default() {
                    self.refine(condition);
                }
            }
            Condition::Fails(reg) => {
                if let Some([condition]) = self.conditions(reg).as_deref() {
                    self.refine(condition.negated());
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
    }

    /// Computes whether `lhs` "subsumes" (implies) `rhs`.
    pub fn subsumes(&self, lhs: &Fact, rhs: &Fact) -> bool {
        match (lhs, rhs) {
            // Reflexivity.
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
            ) => {
                // If the bitwidths we're claiming facts about are the
                // same, or the left-hand-side makes a claim about a
                // wider bitwidth, and if the right-hand-side range is
                // larger than the left-hand-side range, than the LHS
                // subsumes the RHS.
                //
                // In other words, we can always expand the claimed
                // possible value range.
                bw_lhs >= bw_rhs && max_lhs <= max_rhs && min_lhs >= min_rhs
            }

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
            ) => {
                // Nearly same as above, but with dynamic-expression
                // comparisons. Note that we require equal bitwidths
                // here: unlike in the static case, we don't have
                // fixed values for min and max, so we can't lean on
                // the well-formedness requirements of the static
                // ranges fitting within the bit-width max.
                bw_lhs == bw_rhs && Expr::le(max_lhs, max_rhs) && Expr::le(min_rhs, min_lhs)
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
            ) => {
                ty_lhs == ty_rhs
                    && max_offset_lhs <= max_offset_rhs
                    && min_offset_lhs >= min_offset_rhs
                    && (!*nullable_lhs || *nullable_rhs)
            }

            (
                Fact::DynamicMem {
                    ty: ty_lhs,
                    min: min_lhs,
                    max: max_lhs,
                    nullable: nullable_lhs,
                },
                Fact::DynamicMem {
                    ty: ty_rhs,
                    min: min_rhs,
                    max: max_rhs,
                    nullable: nullable_rhs,
                },
            ) => {
                ty_lhs == ty_rhs
                    && Expr::le(max_lhs, max_rhs)
                    && Expr::le(min_rhs, min_lhs)
                    && (!*nullable_lhs || *nullable_rhs)
            }

            // Constant zero subsumes nullable DynamicMem pointers.
            (
                Fact::Range {
                    bit_width,
                    min: 0,
                    max: 0,
                },
                Fact::DynamicMem { nullable: true, .. },
            ) if *bit_width == self.pointer_width => true,

            _ => false,
        }
    }

    /// Computes whether the optional fact `lhs` subsumes (implies)
    /// the optional fact `lhs`. A `None` never subsumes any fact, and
    /// is always subsumed by any fact at all (or no fact).
    pub fn subsumes_fact_optionals(&self, lhs: Option<&Fact>, rhs: Option<&Fact>) -> bool {
        match (lhs, rhs) {
            (None, None) => true,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (Some(lhs), Some(rhs)) => self.subsumes(lhs, rhs),
        }
    }

    /// Computes whatever fact can be known about the sum of two
    /// values with attached facts. The add is performed to the given
    /// bit-width. Note that this is distinct from the machine or
    /// pointer width: e.g., many 64-bit machines can still do 32-bit
    /// adds that wrap at 2^32.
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
                Fact::DynamicMem {
                    ty,
                    min: min_dynamic,
                    max: max_dynamic,
                    nullable,
                },
            )
            | (
                Fact::DynamicMem {
                    ty,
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
                Some(Fact::DynamicMem {
                    ty: *ty,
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

    /// Computes the `uextend` of a value with the given facts.
    pub fn uextend(&self, fact: &Fact, from_width: u16, to_width: u16) -> Option<Fact> {
        if from_width == to_width {
            return Some(fact.clone());
        }

        let result = match fact {
            // If the claim is already for a same-or-wider value and the min
            // and max are within range of the narrower value, we can
            // claim the same range.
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

            // Otherwise, we can at least claim that the value is
            // within the range of `from_width`.
            Fact::Range { .. } => Some(Fact::max_range_for_width_extended(from_width, to_width)),

            _ => None,
        };
        trace!("uextend: fact {fact:?} from {from_width} to {to_width} -> {result:?}");
        result
    }

    /// Computes the `sextend` of a value with the given facts.
    pub fn sextend(&self, fact: &Fact, from_width: u16, to_width: u16) -> Option<Fact> {
        match fact {
            // If we have a defined value in bits 0..bit_width, and
            // the MSB w.r.t. `from_width` is *not* set, then we can
            // do the same as `uextend`.
            Fact::Range {
                bit_width,
                // We can ignore `min`: it is always <= max in
                // unsigned terms, and we check max's LSB below.
                min: _,
                max,
            } if *bit_width == from_width && (*max & (1 << (*bit_width - 1)) == 0) => {
                self.uextend(fact, from_width, to_width)
            }
            _ => None,
        }
    }

    /// Computes the bit-truncation of a value with the given fact.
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

    /// Scales a value with a fact by a known constant.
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

    /// Left-shifts a value with a fact by a known constant.
    pub fn shl(&self, fact: &Fact, width: u16, amount: u16) -> Option<Fact> {
        if amount >= 32 {
            return None;
        }
        let factor: u32 = 1 << amount;
        self.scale(fact, width, factor)
    }

    /// Offsets a value with a fact by a known amount.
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
            Fact::DynamicMem {
                ty,
                min,
                max,
                nullable: false,
            } => {
                let min = min.offset(offset)?;
                let max = max.offset(offset)?;
                Some(Fact::DynamicMem {
                    ty: *ty,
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
        let (Fact::Mem { ty, .. } | Fact::DynamicMem { ty, .. }) = pointer else {
            return None;
        };
        if !matches!(self.function.memory_types[*ty], ir::MemoryTypeData::Array { .. }) {
            return None;
        }
        let (mut index, mut scale) = (index, scale);
        while let Some(&(base, factor)) = self.scope.borrow().scaled.get(&index) {
            index = base;
            scale = scale.checked_mul(factor)?;
        }
        let index = self.symbol(index)?;
        let term = |offset: i64| Expr {
            base: Some(index),
            scale,
            offset,
        };
        let result = match pointer {
            Fact::Mem {
                ty,
                min_offset,
                max_offset,
                nullable: false,
            } => Some(Fact::DynamicMem {
                ty: *ty,
                min: term(i64::try_from(*min_offset).ok()?),
                max: term(i64::try_from(*max_offset).ok()?),
                nullable: false,
            }),
            Fact::DynamicMem {
                ty,
                min: Expr {
                    base: None,
                    offset: low,
                    ..
                },
                max: Expr {
                    base: None,
                    offset: high,
                    ..
                },
                nullable: false,
            } => Some(Fact::DynamicMem {
                ty: *ty,
                min: term(*low),
                max: term(*high),
                nullable: false,
            }),
            _ => None,
        };
        trace!("index: {pointer:?} + {scale} * {index} -> {result:?}");
        result
    }

    /// Check that accessing memory via a pointer with this fact, with
    /// a memory access of the given size, is valid.
    ///
    /// If valid, returns the memory type and offset into that type
    /// that this address accesses, if known, or `None` if the range
    /// doesn't constrain the access to exactly one location.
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
                    ir::MemoryTypeData::Array { header, .. } if end_offset <= *header => Ok(exact),
                    ir::MemoryTypeData::Array {
                        header,
                        stride,
                        length,
                        ..
                    } => {
                        ensure!(*min_offset >= *header, OutOfBounds);
                        let last = i64::try_from(*max_offset).map_err(|_| PccError::Overflow)?;
                        self.check_payload(&Expr::constant(last), size, *header, *stride, *length)?;
                        Ok(None)
                    }
                    ir::MemoryTypeData::Empty => bail!(OutOfBounds),
                }
            }
            Fact::DynamicMem {
                ty,
                min,
                max,
                nullable: false,
            } => match &self.function.memory_types[*ty] {
                ir::MemoryTypeData::Array {
                    header,
                    stride,
                    length,
                    ..
                } => {
                    ensure!(self.at_least(min, *header), OutOfBounds);
                    self.check_payload(max, size, *header, *stride, *length)?;
                    Ok(None)
                }
                _ => bail!(OutOfBounds),
            },
            _ => bail!(OutOfBounds),
        }
    }

    fn at_least(&self, expr: &Expr, bound: u64) -> bool {
        let need = i128::from(bound) - i128::from(expr.offset);
        let Some(value) = expr.base else {
            return need <= 0;
        };
        let least = -(-need).div_euclid(i128::from(expr.scale));
        match (self.node(value), i64::try_from(-least)) {
            (Some(node), Ok(c)) => self.holds(Node::Zero, node, c),
            _ => false,
        }
    }

    fn check_payload(
        &self,
        last: &Expr,
        size: u32,
        header: u64,
        stride: u32,
        length: ir::Value,
    ) -> PccResult<()> {
        let length = self.node(length).ok_or(PccError::OutOfBounds)?;
        let stride = i128::from(stride);
        let slack = i128::from(header) - i128::from(last.offset) - i128::from(size);
        let fits = match last.base {
            None => {
                let least = -slack.div_euclid(stride);
                i64::try_from(-least).is_ok_and(|c| self.holds(Node::Zero, length, c))
            }
            Some(value) if i128::from(last.scale) == stride => {
                match (self.node(value), i64::try_from(slack.div_euclid(stride))) {
                    (Some(index), Ok(c)) => self.holds(index, length, c),
                    _ => false,
                }
            }
            Some(_) => false,
        };
        ensure!(fits, OutOfBounds);
        Ok(())
    }

    /// Get the access struct field, if any, by a pointer with the
    /// given fact and an access of the given type.
    pub fn struct_field<'b>(
        &'b self,
        fact: &Fact,
        access_ty: ir::Type,
    ) -> PccResult<Option<&'b ir::MemoryTypeField>> {
        let (ty, offset) = match self.check_address(fact, access_ty.bytes())? {
            Some((ty, offset)) => (ty, offset),
            None => return Ok(None),
        };

        if let ir::MemoryTypeData::Struct { fields, .. } | ir::MemoryTypeData::Array { fields, .. } =
            &self.function.memory_types[ty]
        {
            let field = fields
                .iter()
                .find(|field| field.offset == offset)
                .ok_or(PccError::InvalidFieldOffset)?;
            if field.ty != access_ty {
                bail!(BadFieldType);
            }
            Ok(Some(field))
        } else {
            // Access to valid memory, but not a struct: no facts can be attached to the result.
            Ok(None)
        }
    }

    /// Check a load, and determine what fact, if any, the result of the load might have.
    pub fn load<'b>(&'b self, fact: &Fact, access_ty: ir::Type) -> PccResult<Option<&'b Fact>> {
        Ok(self
            .struct_field(fact, access_ty)?
            .and_then(|field| field.fact()))
    }

    /// Check a store.
    pub fn store(
        &self,
        fact: &Fact,
        access_ty: ir::Type,
        data_fact: Option<&Fact>,
    ) -> PccResult<()> {
        if let Some(field) = self.struct_field(fact, access_ty)? {
            // If it's a read-only field, disallow.
            if field.readonly {
                bail!(WriteToReadOnlyField);
            }
            // Check that the fact on the stored data subsumes the field's fact.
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

pub(crate) fn named_values(f: &ir::Function) -> Vec<ir::Value> {
    let field_facts = f.memory_types.values().flat_map(|data| match data {
        ir::MemoryTypeData::Struct { fields, .. } | ir::MemoryTypeData::Array { fields, .. } => fields.as_slice(),
        _ => &[],
    });
    let mut named: Vec<ir::Value> = f
        .dfg
        .facts
        .values()
        .flatten()
        .chain(field_facts.filter_map(|field| field.fact()))
        .flat_map(Fact::exprs)
        .filter_map(|expr| expr.base)
        .collect();
    for data in f.memory_types.values() {
        if let ir::MemoryTypeData::Array { length, root, .. } = data {
            named.extend([*length, *root]);
        }
    }
    named.into_iter().map(|value| f.dfg.resolve_aliases(value)).collect()
}

/// Top-level entry point after compilation: this checks the facts in
/// VCode.
pub fn check_vcode_facts<B: LowerBackend + TargetIsa>(
    f: &ir::Function,
    vcode: &mut VCode<B::MInst>,
    backend: &B,
) -> PccResult<()> {
    let ctx = FactContext::with_symbols(
        f,
        backend.triple().pointer_width().unwrap().bits().into(),
        vcode.symbols(),
        vcode.num_vregs(),
    );
    let arrays = arrays(&ctx, f)?;
    let idom = immediate_dominators(vcode);
    let mut children: Vec<Vec<BlockIndex>> = vec![Vec::new(); vcode.num_blocks()];
    for (block, dominator) in idom.iter().enumerate() {
        if let Some(dominator) = *dominator
            && dominator.index() != block
        {
            children[dominator.index()].push(BlockIndex::new(block));
        }
    }
    enum Step {
        Enter(BlockIndex),
        Leave(usize, usize),
    }
    let mut edges = crate::FxHashMap::default();
    let mut visited = 0usize;
    let mut steps = vec![Step::Enter(vcode.entry_block())];
    while let Some(step) = steps.pop() {
        match step {
            Step::Leave(bounds, defined) => ctx.restore(bounds, defined),
            Step::Enter(block) => {
                visited += 1;
                let (bounds, defined) = ctx.mark();
                steps.push(Step::Leave(bounds, defined));
                if let Err(e) = check_block(&ctx, vcode, backend, block, &idom, &arrays, &mut edges) {
                    log::info!("Error checking block {block:?}");
                    return Err(e);
                }
                for &child in children[block.index()].iter().rev() {
                    steps.push(Step::Enter(child));
                }
            }
        }
    }
    ensure!(visited == vcode.num_blocks(), UnsupportedFact);
    Ok(())
}

#[derive(Default)]
struct Arrays {
    lengths: crate::FxHashMap<u32, (u64, u64)>,
    roots: crate::FxHashMap<u32, ir::MemoryType>,
}

fn arrays(ctx: &FactContext, f: &ir::Function) -> PccResult<Arrays> {
    let is_array = |ty: ir::MemoryType| matches!(f.memory_types[ty], ir::MemoryTypeData::Array { .. });
    let names_array = |fact: &Fact| match fact {
        Fact::Mem { ty, .. } | Fact::DynamicMem { ty, .. } => is_array(*ty),
        _ => false,
    };
    let entry = f.layout.entry_block().ok_or(PccError::UnsupportedFact)?;
    ensure!(
        !f.dfg.block_params(entry).iter().filter_map(|param| f.dfg.facts[*param].as_ref()).any(names_array),
        UnsupportedFact
    );
    let mut arrays = Arrays::default();
    for (ty, data) in f.memory_types.iter() {
        let fields = match data {
            ir::MemoryTypeData::Struct { fields, .. } => fields,
            ir::MemoryTypeData::Array {
                header,
                stride,
                length,
                length_offset,
                root,
                fields,
            } => {
                ensure!(*stride > 0, UnsupportedFact);
                let field = fields
                    .iter()
                    .find(|field| field.offset == *length_offset)
                    .ok_or(PccError::InvalidFieldOffset)?;
                ensure!(field.ty == I64 && *length_offset + 8 <= *header, BadFieldType);
                let Some(Fact::Range {
                    bit_width: 64,
                    min,
                    max,
                }) = field.fact
                else {
                    bail!(UnsupportedFact);
                };
                let payload = i128::from(max) * i128::from(*stride) + i128::from(*header);
                ensure!(payload <= i128::from(i64::MAX), Overflow);
                let scope = ctx.scope.borrow();
                if let Some(&reg) = scope.nodes.get(root) {
                    ensure!(arrays.roots.insert(reg, ty).is_none(), UnsupportedFact);
                }
                if let Some(&reg) = scope.nodes.get(length) {
                    arrays.lengths.insert(reg, (min, max));
                }
                fields
            }
            _ => continue,
        };
        ensure!(!fields.iter().filter_map(|field| field.fact()).any(names_array), UnsupportedFact);
    }
    Ok(arrays)
}

fn immediate_dominators<I: crate::machinst::VCodeInst>(vcode: &VCode<I>) -> Vec<Option<BlockIndex>> {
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
    idom
}

fn check_block<B: LowerBackend + TargetIsa>(
    ctx: &FactContext,
    vcode: &mut VCode<B::MInst>,
    backend: &B,
    block: BlockIndex,
    idom: &[Option<BlockIndex>],
    arrays: &Arrays,
    edges: &mut crate::FxHashMap<(BlockIndex, BlockIndex), Condition>,
) -> PccResult<()> {
    if let [pred] = *vcode.block_preds(block)
        && idom[block.index()] == Some(pred)
        && let Some(condition) = edges.get(&(pred, block))
    {
        ctx.refine(*condition);
    }
    for param in vcode.block_params(block).to_vec() {
        let reg = param.vreg() as u32;
        ensure!(!arrays.lengths.contains_key(&reg), UnsupportedFact);
        root(vcode, arrays, param);
        ctx.define(vcode.vreg_fact(param), reg, None, false)?;
    }
    let mut flow_state = B::FactFlowState::default();
    for inst in vcode.block_insns(block).iter() {
        if let Err(e) = backend.check_fact(ctx, vcode, inst, &mut flow_state) {
            log::info!("Error checking instruction: {:?}", vcode[inst]);
            return Err(e);
        }
        let axiom = crate::machinst::MachInst::is_args(&vcode[inst]);
        let defs: Vec<VReg> = vcode
            .inst_operands(inst)
            .iter()
            .filter(|operand| operand.kind() == regalloc2::OperandKind::Def)
            .map(|operand| operand.vreg())
            .collect();
        let loaded_length = ctx.scope.borrow_mut().loaded_length.take();
        for def in defs {
            let reg = def.vreg() as u32;
            let length = match arrays.lengths.get(&reg) {
                Some(&bounds) if loaded_length == Some(reg) && !axiom => Some(bounds),
                Some(_) => bail!(UnsupportedFact),
                None => None,
            };
            root(vcode, arrays, def);
            ctx.define(vcode.vreg_fact(def), reg, length, !axiom)?;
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
                check_arguments(ctx, vcode, block, inst, succ_index, succ, condition, &arrays.roots)?;
            }
        }
    }
    Ok(())
}

fn root<I: crate::machinst::VCodeInst>(vcode: &mut VCode<I>, arrays: &Arrays, vreg: VReg) {
    if let Some(&ty) = arrays.roots.get(&(vreg.vreg() as u32)) {
        vcode.set_vreg_fact(
            vreg,
            Fact::Mem {
                ty,
                min_offset: 0,
                max_offset: 0,
                nullable: false,
            },
        );
    }
}

fn check_arguments<I: crate::machinst::VCodeInst>(
    ctx: &FactContext,
    vcode: &VCode<I>,
    block: BlockIndex,
    inst: crate::machinst::InsnIndex,
    succ_index: usize,
    succ: BlockIndex,
    condition: Option<Condition>,
    roots: &crate::FxHashMap<u32, ir::MemoryType>,
) -> PccResult<()> {
    let args = vcode.branch_blockparams(block, inst, succ_index);
    let params = vcode.block_params(succ);
    let passed: crate::FxHashMap<u32, u32> = params
        .iter()
        .zip(args)
        .map(|(param, arg)| (param.vreg() as u32, arg.vreg() as u32))
        .collect();
    let (bounds, defined) = ctx.mark();
    if let Some(condition) = condition {
        ctx.refine(condition);
    }
    let mut result = Ok(());
    for (arg, param) in args.iter().zip(params) {
        let arg_fact = vcode.vreg_fact(*arg);
        let Some(param_fact) = vcode.vreg_fact(*param).filter(|_| !roots.contains_key(&(param.vreg() as u32))) else {
            continue;
        };
        let proved = || {
            ctx.bounds(param_fact, Node::Reg(arg.vreg() as u32), &passed)
                .is_some_and(|bounds| bounds.iter().all(|&(x, y, c)| ctx.holds(x, y, c)))
        };
        let holds = match param_fact {
            Fact::DynamicRange { .. } => proved(),
            Fact::Range { .. } => ctx.subsumes_fact_optionals(arg_fact, Some(param_fact)) || proved(),
            _ => !ctx.mentions(param_fact, &passed) && ctx.subsumes_fact_optionals(arg_fact, Some(param_fact)),
        };
        if !holds {
            result = Err(PccError::UnsupportedBlockparam);
            break;
        }
    }
    ctx.restore(bounds, defined);
    result
}
