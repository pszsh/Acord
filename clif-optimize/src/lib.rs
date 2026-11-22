#[cfg(test)]
mod codegen;
mod dead;
mod decided;
mod edges;
mod folded;
mod forward;
mod inline;
mod promote;
mod ranges;
mod share;
mod thread;

pub use dead::dead;
pub use inline::{ALWAYS_LIMIT, Body, CALLEE_LIMIT, Unit, inline_bottom_up, referenced_ids, Watch};
pub use share::Overlaps;
