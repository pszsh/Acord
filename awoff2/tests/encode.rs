use awoff2::{decode, encode, sfnt, Sfnt};

const REFERENCE: &[u8] = include_bytes!("fixtures/truetype-reference.ttf");
const TRANSFORMED: &[u8] = include_bytes!("fixtures/truetype.woff2");

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted {
        return Ok(());
    }
    Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
}

fn without_adjustment(mut font: Sfnt) -> Sfnt {
    if let Some((_, head)) = font.tables.iter_mut().find(|(tag, _)| tag == b"head") {
        head[8..12].copy_from_slice(&[0; 4]);
    }
    font.tables.sort_by_key(|(tag, _)| *tag);
    font
}

fn loca_format(font: &Sfnt) -> i16 {
    let head = font.table(b"head").expect("a TrueType font has a head table");
    i16::from_be_bytes([head[50], head[51]])
}

fn round_trip(font: &Sfnt) -> Sfnt {
    sfnt::read(&decode(&encode(font)).expect("a font encoded here decodes")).expect("a decoded font reads as an sfnt")
}

#[test]
fn a_font_written_as_woff2_decodes_to_the_same_tables_and_a_different_font_does_not() {
    let reference = sfnt::read(REFERENCE).expect("the reference font reads as an sfnt");
    let other = sfnt::read(&decode(TRANSFORMED).expect("the transformed fixture decodes")).expect("it reads as an sfnt");
    let back = without_adjustment(round_trip(&reference));
    is(
        (back == without_adjustment(reference.clone()), back == without_adjustment(other)),
        (true, false),
        "the reference font through encode and decode, compared with itself, then with another font",
    )
    .expect("every table comes back byte for byte, and the comparison tells two fonts apart");
}

mod from_a_font_written_as_woff2_decodes_to_the_same_tables_and_a_different_font_does_not {
    use super::*;

    #[test]
    fn a_short_loca_stays_short_and_a_rebuilt_glyf_gets_a_long_one() {
        let reference = sfnt::read(REFERENCE).expect("the reference font reads as an sfnt");
        let rebuilt = sfnt::read(&decode(TRANSFORMED).expect("the transformed fixture decodes")).expect("it reads as an sfnt");
        is(
            (loca_format(&reference), loca_format(&round_trip(&reference)), loca_format(&rebuilt)),
            (0, 0, 1),
            "the reference font's loca format, after a round trip with glyf stored as is, then a font whose glyf the decoder rebuilt",
        )
        .expect("the decoder marks loca long only where it wrote loca itself, so a font stored as is keeps its own format");
    }
}
