use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn formula_refs_simple() {
        let f = parse_formula("@budget:A1 + @budget:B2").unwrap();
        let refs = f.refs("");
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0].table, "budget");
        assert_eq!((refs[0].from, refs[0].to), ((0, 0), (0, 0)));
        assert_eq!(refs[1].table, "budget");
        assert_eq!((refs[1].from, refs[1].to), ((1, 1), (1, 1)));
    }

    #[test]
    fn formula_refs_bare_with_current_table() {
        let f = parse_formula("A1 + B2").unwrap();
        let refs = f.refs("budget");
        assert_eq!(refs.len(), 2);
        assert!(refs.iter().all(|r| r.table == "budget" && r.block.is_none()));
    }

    #[test]
    fn a_range_reference_is_one_span_that_covers_its_cells_however_many_there_are() {
        let spans = |text: &str| parse_formula(text).expect("the formula parses").refs("");
        let (small, huge) = (spans("@t:B2:A1"), spans("@t:A1:A4000000000"));
        let covered = [(0, 0), (1, 1), (2, 1)].map(|cell| small[0].covers(cell));
        let reached = [(0, 3_999_999_999), (1, 0)].map(|cell| huge[0].covers(cell));
        assert_eq!((small.len(), covered, huge.len(), reached), (1, [true, true, false], 1, [true, false]));
    }

    #[test]
    fn formula_refs_cross_block() {
        let f = parse_formula("@second::local:A1").unwrap();
        let refs = f.refs("");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].block.as_deref(), Some("second"));
        assert_eq!(refs[0].table, "local");
    }
