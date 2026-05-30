use crate::interp::*;

#[allow(unused_imports)]
use super::helpers::*;

    #[test]
    fn use_statement_parses() {
        let mut interp = Interpreter::new();
        assert!(interp.exec("use budget").is_ok());
        assert!(interp.exec("use budget::ramp").is_ok());
    }

    #[test]
    fn extract_use_decls() {
        let text = "let x = 5\nuse calculations\nSome prose\nuse budget::ramp\n/= x";
        let decls = extract_use_declarations(text);
        assert_eq!(decls.len(), 2);
        assert_eq!(decls[0].segments, vec!["calculations"]);
        assert!(!decls[0].wildcard);
        assert_eq!(decls[1].segments, vec!["budget", "ramp"]);
        assert!(!decls[1].wildcard);
    }

    #[test]
    fn extract_use_skips_invalid() {
        let text = "use\nuse 123\nuse valid_module";
        let decls = extract_use_declarations(text);
        assert_eq!(decls.len(), 1);
        assert_eq!(decls[0].segments, vec!["valid_module"]);
    }

    #[test]
    fn extract_use_supports_n_depth_paths() {
        let text = "use a::b::c\nuse a::b::*\nuse a::b::c::d";
        let decls = extract_use_declarations(text);
        assert_eq!(decls.len(), 3);
        assert_eq!(decls[0].segments, vec!["a", "b", "c"]);
        assert!(!decls[0].wildcard);
        assert_eq!(decls[1].segments, vec!["a", "b"]);
        assert!(decls[1].wildcard);
        assert_eq!(decls[2].segments, vec!["a", "b", "c", "d"]);
        assert!(!decls[2].wildcard);
    }

    #[test]
    fn module_exports_and_import() {
        let mut module_a = Interpreter::new();
        module_a.exec("let x = 42").unwrap();
        module_a.exec("fn double(n) {\n    n * 2\n}").unwrap();
        let exports = module_a.exports();
        assert!(exports.vars.contains_key("x"));
        assert!(exports.fns.contains_key("double"));

        let mut module_b = Interpreter::new();
        module_b.import_all(&exports);
        let val = module_b.eval("x").unwrap();
        assert!(matches!(val, Value::Number(n) if n == 42.0));
        let val = module_b.eval("double(5)").unwrap();
        assert!(matches!(val, Value::Number(n) if n == 10.0));
    }

    #[test]
    fn import_specific_item() {
        let mut module_a = Interpreter::new();
        module_a.exec("let x = 1").unwrap();
        module_a.exec("let y = 2").unwrap();
        let exports = module_a.exports();

        let mut module_b = Interpreter::new();
        assert!(module_b.import_item(&exports, "x"));
        assert!(module_b.eval("x").is_ok());
        assert!(module_b.eval("y").is_err());
    }
