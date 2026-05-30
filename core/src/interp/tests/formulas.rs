use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn formula_refs_simple() {
        let f = parse_formula("@budget:A1 + @budget:B2").unwrap();
        let refs = f.refs("");
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0].table, "budget");
        assert_eq!(refs[0].cell, (0, 0));
        assert_eq!(refs[1].table, "budget");
        assert_eq!(refs[1].cell, (1, 1));
    }

    #[test]
    fn formula_refs_bare_with_current_table() {
        let f = parse_formula("A1 + B2").unwrap();
        let refs = f.refs("budget");
        assert_eq!(refs.len(), 2);
        assert!(refs.iter().all(|r| r.table == "budget" && r.block.is_none()));
    }

    #[test]
    fn formula_refs_range_expands() {
        let f = parse_formula("@t:A1:B2").unwrap();
        let refs = f.refs("");
        assert_eq!(refs.len(), 4);
    }

    #[test]
    fn formula_refs_cross_block() {
        let f = parse_formula("@second::local:A1").unwrap();
        let refs = f.refs("");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].block.as_deref(), Some("second"));
        assert_eq!(refs[0].table, "local");
    }
