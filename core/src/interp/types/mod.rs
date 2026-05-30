mod annotation;
mod canonical;
mod cast;

pub(crate) use annotation::{apply_fn_return_type, apply_type_annotation};
pub(crate) use cast::value_is_kind;
