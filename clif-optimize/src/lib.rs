#[cfg(test)]
mod codegen;
mod dead;
mod decided;
#[cfg(test)]
mod facts;
mod inline;
mod promote;
mod share;
mod thread;

pub use dead::dead;
pub use inline::{ALWAYS_LIMIT, Body, CALLEE_LIMIT, Unit, inline_bottom_up, referenced_ids};
pub use share::Overlaps;
