use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn cell_address_parses_a1() {
        assert_eq!(parse_cell_address("A1"), Some((0, 0)));
        assert_eq!(parse_cell_address("a1"), Some((0, 0)));
        assert_eq!(parse_cell_address("B3"), Some((1, 2)));
        assert_eq!(parse_cell_address("Z99"), Some((25, 98)));
    }

    #[test]
    fn cell_address_parses_multi_letter_cols() {
        assert_eq!(parse_cell_address("AA1"), Some((26, 0)));
        assert_eq!(parse_cell_address("AB1"), Some((27, 0)));
        assert_eq!(parse_cell_address("BA1"), Some((52, 0)));
    }

    #[test]
    fn cell_address_rejects_malformed() {
        assert_eq!(parse_cell_address(""), None);
        assert_eq!(parse_cell_address("1A"), None);
        assert_eq!(parse_cell_address("A"), None);
        assert_eq!(parse_cell_address("1"), None);
        assert_eq!(parse_cell_address("A0"), None);
        assert_eq!(parse_cell_address("A1B"), None);
    }

    #[test]
    fn display_addr_roundtrip() {
        for col in 0..60u32 {
            for row in 0..30u32 {
                let s = display_addr(col, row);
                assert_eq!(parse_cell_address(&s), Some((col, row)));
            }
        }
    }

    #[test]
    fn cell_address_case_insensitive_parse() {
        let mut i = Interpreter::new();
        i.register_table("budget", vec![vec!["7".into()]]);
        let v = i.eval("@BUDGET:a1").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 7.0));
    }

    #[test]
    fn read_cell_number() {
        let mut i = Interpreter::new();
        i.register_table("budget", vec![
            vec!["10".into(), "20".into()],
            vec!["30".into(), "40".into()],
        ]);
        let v = i.eval("@Budget:A1").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 10.0));
        let v = i.eval("@Budget:B2").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 40.0));
    }

    #[test]
    fn read_cell_str() {
        let mut i = Interpreter::new();
        i.register_table("t", vec![vec!["hello".into(), "world".into()]]);
        let v = i.eval("@t:A1").unwrap();
        assert!(matches!(v, Value::Str(ref s) if s == "hello"));
    }

    #[test]
    fn cell_arithmetic() {
        let mut i = Interpreter::new();
        i.register_table("b", vec![vec!["10".into(), "20".into()]]);
        let v = i.eval("@b:A1 + @b:B1").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 30.0));
    }

    #[test]
    fn cell_ref_unknown_table_errors() {
        let mut i = Interpreter::new();
        assert!(i.eval("@Nope:A1").is_err());
    }

    #[test]
    fn cell_ref_out_of_bounds_errors() {
        let mut i = Interpreter::new();
        i.register_table("t", vec![vec!["1".into()]]);
        assert!(i.eval("@t:Z99").is_err());
    }

    #[test]
    fn whole_table_snapshot() {
        let mut i = Interpreter::new();
        i.register_table("b", vec![vec!["1".into(), "2".into()], vec!["3".into(), "4".into()]]);
        let v = i.eval("@b").unwrap();
        let outer = match v { Value::Array(a) => a, _ => panic!("not array") };
        assert_eq!(outer.len(), 2);
        let first = match &outer[0] { Value::Array(a) => a, _ => panic!("not array") };
        assert_eq!(first.len(), 2);
        assert!(matches!(first[0], Value::Number(n) if n == 1.0));
    }

    #[test]
    fn cross_block_qualified_ref() {
        let mut i = Interpreter::new();
        i.register_table("second::local", vec![vec!["7".into()]]);
        let v = i.eval("@second::local:A1").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 7.0));
    }

    #[test]
    fn bare_ref_uses_current_block() {
        let mut i = Interpreter::new();
        i.register_table("second::local", vec![vec!["7".into()]]);
        i.set_current_block(Some("second"));
        let v = i.eval("@local:A1").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 7.0));
    }

    #[test]
    fn bare_cell_ref_inside_cell_formula() {
        let mut i = Interpreter::new();
        i.register_table("budget", vec![vec!["10".into(), "20".into()]]);
        i.set_current_table(Some("budget"));
        let f = parse_formula("A1 + B1").unwrap();
        let v = i.eval_formula(&f).unwrap();
        assert!(matches!(v, Value::Number(n) if n == 30.0));
    }

    #[test]
    fn range_ref_returns_2d_array() {
        let mut i = Interpreter::new();
        i.register_table("b", vec![
            vec!["1".into(), "2".into(), "3".into()],
            vec!["4".into(), "5".into(), "6".into()],
            vec!["7".into(), "8".into(), "9".into()],
        ]);
        let v = i.eval("@b:A1:B2").unwrap();
        let outer = match v { Value::Array(a) => a, _ => panic!() };
        assert_eq!(outer.len(), 2);
        let row0 = match &outer[0] { Value::Array(a) => a, _ => panic!() };
        assert_eq!(row0.len(), 2);
        assert!(matches!(row0[0], Value::Number(n) if n == 1.0));
        assert!(matches!(row0[1], Value::Number(n) if n == 2.0));
        let row1 = match &outer[1] { Value::Array(a) => a, _ => panic!() };
        assert!(matches!(row1[0], Value::Number(n) if n == 4.0));
    }

    #[test]
    fn range_bracket_syntax() {
        let mut i = Interpreter::new();
        i.register_table("b", vec![
            vec!["1".into(), "2".into()],
            vec!["3".into(), "4".into()],
        ]);
        let v = i.eval("@b[A1:B2]").unwrap();
        let outer = match v { Value::Array(a) => a, _ => panic!() };
        assert_eq!(outer.len(), 2);
    }

    #[test]
    fn cell_assign_mutates_table() {
        let mut i = Interpreter::new();
        i.register_table("b", vec![vec!["0".into(), "0".into()]]);
        i.exec("@b:A1 = 42").unwrap();
        let v = i.eval("@b:A1").unwrap();
        assert!(matches!(v, Value::Number(n) if n == 42.0));
    }

    #[test]
    fn cell_assign_logs_write() {
        let mut i = Interpreter::new();
        i.register_table("b", vec![vec!["0".into()]]);
        i.exec("@b:A1 = 99").unwrap();
        let writes = i.drain_table_writes();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].table_key, "b");
        assert_eq!(writes[0].cell, (0, 0));
        assert_eq!(writes[0].value, "99");
    }

    #[test]
    fn cell_assign_drain_is_idempotent() {
        let mut i = Interpreter::new();
        i.register_table("b", vec![vec!["0".into()]]);
        i.exec("@b:A1 = 1").unwrap();
        let first = i.drain_table_writes();
        assert_eq!(first.len(), 1);
        let second = i.drain_table_writes();
        assert!(second.is_empty());
    }

    #[test]
    fn cell_assign_rejects_whole_table_target() {
        let mut i = Interpreter::new();
        i.register_table("b", vec![vec!["0".into()]]);
        assert!(i.exec("@b = 1").is_err());
    }

    #[test]
    fn cell_assign_rejects_range_target() {
        let mut i = Interpreter::new();
        i.register_table("b", vec![vec!["0".into(), "0".into()]]);
        assert!(i.exec("@b:A1:B1 = 1").is_err());
    }

#[test]
fn a_cell_range_is_refused_past_the_iteration_limit_and_read_within_it() {
    let read = |range: &str| {
        let mut i = Interpreter::new();
        i.set_limits(crate::interp::limits::Limits { call_depth: None, iterations: Some(10), number_digits: None });
        i.register_table("t", vec![vec!["1".into()], vec!["2".into()]]);
        i.eval(&format!("len({range})")).map(|v| v.display()).map_err(|e| e.to_string())
    };
    assert_eq!([read("@t:A1:A10"), read("@t:A1:A11")], [Ok("10".to_string()), Err("range too large (11 elements)".to_string())]);
}
