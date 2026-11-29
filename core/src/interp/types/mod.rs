mod annotation;
mod canonical;
mod cast;

pub use cast::value_is_kind;
pub use canonical::{held_annotation, is_known_type};
pub(crate) use canonical::canonical_type;
