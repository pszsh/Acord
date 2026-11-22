//! Proof-carrying code: contracts on signatures and fields.

use crate::ir;
use crate::ir::types::*;
use core::fmt;

#[cfg(feature = "enable-serde")]
use serde_derive::{Deserialize, Serialize};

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
    #[allow(missing_docs)]
    Text,
    #[allow(missing_docs)]
    Tuple(alloc::vec::Vec<Option<ArrayLayout>>),
}

impl ArrayLayout {
    fn valid(&self) -> bool {
        let payload = i128::from(self.longest) * i128::from(self.stride) + i128::from(self.header);
        let nested = match &self.elements {
            Elements::Values | Elements::Itself => true,
            Elements::Arrays(layout) => layout.valid(),
            Elements::Text => self.stride == 1,
            Elements::Tuple(slots) => {
                self.stride == 8
                    && self.shortest == slots.len() as u64
                    && self.longest == slots.len() as u64
                    && slots.iter().flatten().all(ArrayLayout::valid)
            }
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
            Elements::Values | Elements::Text | Elements::Tuple(_) => None,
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
            Elements::Text => write!(f, " of text"),
            Elements::Tuple(slots) => {
                write!(f, " of tuple(")?;
                for (at, slot) in slots.iter().enumerate() {
                    if at > 0 {
                        write!(f, ", ")?;
                    }
                    match slot {
                        Some(layout) => write!(f, "({layout})")?,
                        None => write!(f, "value")?,
                    }
                }
                write!(f, ")")
            }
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
        #[allow(missing_docs)]
        lent: bool,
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
            Fact::ArrayPointer { layout, offset, nullable, lent, counted } => {
                write!(f, "array_pointer({layout}, {offset}{}", nullable_flag(*nullable))?;
                if *lent {
                    write!(f, ", lent")?;
                }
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
                    lent: lent_lhs,
                    counted: counted_lhs,
                },
                Fact::ArrayPointer {
                    layout: layout_rhs,
                    offset: offset_rhs,
                    nullable: null_rhs,
                    lent: lent_rhs,
                    counted: counted_rhs,
                },
            ) if layout_lhs == layout_rhs && offset_lhs == offset_rhs && lent_lhs == lent_rhs => Fact::ArrayPointer {
                layout: layout_lhs.clone(),
                offset: *offset_lhs,
                nullable: *null_lhs && *null_rhs,
                lent: *lent_lhs,
                counted: counted_lhs.filter(|argument| counted_rhs == &Some(*argument)),
            },

            _ => Fact::Conflict,
        }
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
