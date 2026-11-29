pub mod differences;
pub mod interval;
mod condition;
mod define;
mod state;
mod walk;

use std::fmt;

use cranelift_codegen::ir::{FuncRef, Function};

pub use walk::check_function;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    R1,
    R2,
    R3,
    R4,
    R5,
    R6,
    R7,
    R11,
    R12,
    R13,
    R14,
    R15,
    R16,
    R17,
    R18,
    R19,
    R20,
    R21,
    R22,
    R26,
    R27,
    R36,
    Unruled,
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Rule::Unruled => write!(f, "an access under no rule"),
            rule => write!(f, "{rule:?}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub rule: Rule,
    pub at: String,
    pub why: String,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} refuses `{}`: {}", self.rule, self.at, self.why)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bytes {
    Fixed(i64),
    Argument(usize, i64),
    Whole,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Param {
    Value,
    State,
    Reads(Bytes),
    Writes(Bytes),
    Fills(Bytes),
    Array,
    Releases,
    Unshares,
    Box,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub params: Vec<Param>,
    pub vouches: Option<usize>,
}

pub enum Callee {
    Compiled,
    Runtime(Option<Entry>),
}

pub trait Callees {
    fn callee(&self, func: &Function, callee: FuncRef) -> Callee;
}

pub const STATUS: i64 = 0;
pub const EVERY: i64 = 1 << 61;

#[cfg(test)]
mod tests;
