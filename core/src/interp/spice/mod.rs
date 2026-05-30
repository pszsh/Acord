mod activation;
mod algebra;
mod format;
mod literal;

pub(crate) use activation::source_enables_spice;
pub(crate) use algebra::{
    combine_unit_additive, combine_unit_div, combine_unit_mul, combine_unit_pow,
    retag_spice, unwrap_spice,
};
pub(crate) use format::format_spice;
pub(crate) use literal::parse_spice_suffix;
