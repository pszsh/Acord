use rustc_abi::{FieldsShape, Variants};

use crate::prelude::*;

const INLINE_ACCESSES: usize = 16;

pub(crate) fn copy_value<'tcx>(
    fx: &mut FunctionCx<'_, '_, 'tcx>,
    to: Pointer,
    from: Pointer,
    layout: TyAndLayout<'tcx>,
    flags: MemFlagsData,
) {
    let mut parts = Vec::new();
    if accesses(fx, layout, 0, &mut parts) {
        let values: Vec<Value> =
            parts.iter().map(|&(offset, ty)| from.offset_i64(fx, offset).load(fx, ty, flags)).collect();
        for (&(offset, _), value) in parts.iter().zip(values) {
            to.offset_i64(fx, offset).store(fx, value, flags);
        }
        return;
    }
    let to = to.get_addr(fx);
    let from = from.get_addr(fx);
    let size = fx.bcx.ins().iconst(fx.pointer_type, i64::try_from(layout.size.bytes()).unwrap());
    fx.bcx.call_memcpy(fx.target_config, to, from, size);
}

fn accesses<'tcx>(
    fx: &FunctionCx<'_, '_, 'tcx>,
    layout: TyAndLayout<'tcx>,
    offset: i64,
    parts: &mut Vec<(i64, Type)>,
) -> bool {
    if layout.is_zst() {
        return true;
    }
    match layout.backend_repr {
        BackendRepr::Scalar(scalar) => parts.push((offset, scalar_to_clif_type(fx.tcx, scalar))),
        BackendRepr::ScalarPair { a, b, b_offset } => {
            parts.push((offset, scalar_to_clif_type(fx.tcx, a)));
            parts.push((offset + i64::try_from(b_offset.bytes()).unwrap(), scalar_to_clif_type(fx.tcx, b)));
        }
        _ => match (&layout.variants, &layout.fields) {
            (Variants::Single { .. }, FieldsShape::Arbitrary { .. }) => {
                for field in 0..layout.fields.count() {
                    let at = offset + i64::try_from(layout.fields.offset(field).bytes()).unwrap();
                    if !accesses(fx, layout.field(fx, field), at, parts) {
                        return false;
                    }
                }
            }
            _ => return chunks(offset, i64::try_from(layout.size.bytes()).unwrap(), parts),
        },
    }
    parts.len() <= INLINE_ACCESSES
}

fn chunks(offset: i64, size: i64, parts: &mut Vec<(i64, Type)>) -> bool {
    let mut at = 0;
    while at < size {
        if parts.len() == INLINE_ACCESSES {
            return false;
        }
        let width = [8, 4, 2, 1].into_iter().find(|&width| size - at >= width).unwrap();
        parts.push((offset + at, Type::int_with_byte_size(width as u16).unwrap()));
        at += width;
    }
    true
}
