use serde::Serialize;
use crate::doc::LineKind;
use crate::interp;

#[derive(Debug, Clone, Serialize)]
pub struct EvalResult {
    pub line: usize,
    pub result: String,
    pub format: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EvalError {
    pub line: usize,
    pub error: String,
    pub span: Option<interp::Span>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocumentResult {
    pub results: Vec<EvalResult>,
    pub errors: Vec<EvalError>,
}

pub fn evaluate_document(text: &str) -> DocumentResult {
    let mut interp = interp::Interpreter::new();
    evaluate_document_with_interp(&mut interp, text)
}

fn render_result(interp: &interp::Interpreter, v: &interp::Value, format: &interp::EvalFormat) -> String {
    match format {
        interp::EvalFormat::Table => {
            value_to_table_json(&interp.render_value(v, interp::DisplayFormat::Table))
        }
        interp::EvalFormat::Tree => {
            value_to_tree_json(&interp.render_value(v, interp::DisplayFormat::Tree))
        }
        interp::EvalFormat::Inline => interp.display_value(v, interp::DisplayFormat::Inline),
    }
}

fn value_to_table_json(val: &interp::Value) -> String {
    match val {
        interp::Value::Array(rows) => {
            let table: Vec<Vec<String>> = rows.iter().map(|row| {
                match row {
                    interp::Value::Array(cols) => cols.iter().map(|c| c.display()).collect(),
                    other => vec![other.display()],
                }
            }).collect();
            serde_json::to_string(&table).unwrap_or_else(|_| val.display())
        }
        _ => val.display(),
    }
}

fn value_to_tree_json(val: &interp::Value) -> String {
    fn to_json(v: &interp::Value) -> serde_json::Value {
        match v {
            interp::Value::Array(items) => {
                serde_json::Value::Array(items.iter().map(to_json).collect())
            }
            interp::Value::Number(n) => {
                serde_json::Value::Number(
                    serde_json::Number::from_f64(*n)
                        .unwrap_or_else(|| serde_json::Number::from(0))
                )
            }
            interp::Value::Bool(b) => serde_json::Value::Bool(*b),
            interp::Value::Str(s) => serde_json::Value::String(s.clone()),
            other => serde_json::Value::String(other.display()),
        }
    }
    serde_json::to_string(&to_json(val)).unwrap_or_else(|_| val.display())
}

pub fn evaluate_line(text: &str) -> Result<String, String> {
    let mut interp = interp::Interpreter::new();
    match interp.eval(text) {
        Ok(v) => Ok(v.display()),
        Err(_) => {
            // cord-expr/cord-trig fallback path
            let graph = cord_expr::parse_expr(text)?;
            let val = cord_trig::eval::evaluate(&graph, 0.0, 0.0, 0.0);
            Ok(format_value(val))
        }
    }
}

fn format_value(val: f64) -> String {
    if val == val.trunc() && val.abs() < 1e15 {
        format!("{}", val as i64)
    } else {
        let s = format!("{:.10}", val);
        let s = s.trim_end_matches('0');
        let s = s.trim_end_matches('.');
        s.to_string()
    }
}

// --- Module evaluation pipeline ---

/// source material for a single module (block).
pub struct ModuleSource {
    pub name: String,
    pub text: String,
    pub is_root: bool,
}

/// per-module evaluation result.
pub struct ModuleResult {
    pub name: String,
    pub doc_result: DocumentResult,
    pub exports: interp::ModuleExports,
}

/// evaluates modules in topological dependency order, auto-importing root exports.
pub fn evaluate_modules(sources: &[ModuleSource]) -> Vec<ModuleResult> {
    use std::collections::HashMap;

    let name_to_idx: HashMap<&str, usize> = sources.iter().enumerate()
        .map(|(i, s)| (s.name.as_str(), i))
        .collect();

    let use_decls: Vec<Vec<interp::UseDecl>> = sources.iter()
        .map(|s| interp::extract_use_declarations(&s.text))
        .collect();

    let n = sources.len();
    let mut in_degree = vec![0usize; n];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); n]; // dep -> dependent module indices

    for (i, decls) in use_decls.iter().enumerate() {
        for decl in decls {
            if let Some(&dep_idx) = name_to_idx.get(decl.root()) {
                if dep_idx != i {
                    dependents[dep_idx].push(i);
                    in_degree[i] += 1;
                }
            }
        }
    }

    // Kahn's algorithm; root modules get queue priority.
    let mut queue: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    for (i, s) in sources.iter().enumerate() {
        if in_degree[i] == 0 {
            if s.is_root {
                queue.push_front(i);
            } else {
                queue.push_back(i);
            }
        }
    }

    let mut order: Vec<usize> = Vec::with_capacity(n);
    while let Some(idx) = queue.pop_front() {
        order.push(idx);
        for &dep in &dependents[idx] {
            in_degree[dep] -= 1;
            if in_degree[dep] == 0 {
                queue.push_back(dep);
            }
        }
    }

    // cyclic modules appended at the end; unresolved deps produce undefined-variable errors.
    for i in 0..n {
        if !order.contains(&i) {
            order.push(i);
        }
    }

    let mut exports_by_name: HashMap<String, interp::ModuleExports> = HashMap::new();
    let mut root_exports: Option<interp::ModuleExports> = None;
    let mut results: Vec<Option<ModuleResult>> = (0..n).map(|_| None).collect();

    for &idx in &order {
        let source = &sources[idx];

        let mut interp = interp::Interpreter::new();

        if !source.is_root {
            if let Some(ref root_exp) = root_exports {
                interp.import_all(root_exp);
            }
        }

        for decl in &use_decls[idx] {
            if let Some(module_exports) = exports_by_name.get(decl.root()) {
                if decl.wildcard || decl.segments.len() < 2 {
                    interp.import_all(module_exports);
                } else if let Some(item) = decl.segments.last() {
                    interp.import_item(module_exports, item);
                }
            }
        }

        let doc_result = evaluate_document_with_interp(&mut interp, &source.text);
        let module_exports = interp.exports();

        if source.is_root {
            root_exports = Some(module_exports.clone());
        }
        exports_by_name.insert(source.name.clone(), module_exports.clone());

        results[idx] = Some(ModuleResult {
            name: source.name.clone(),
            doc_result,
            exports: module_exports,
        });
    }

    results.into_iter().flatten().collect()
}

/// evaluates a document's text using a pre-populated interpreter.
pub fn evaluate_document_with_interp(interp: &mut interp::Interpreter, text: &str) -> DocumentResult {
    let classified = {
        let interp_ref: &interp::Interpreter = interp;
        crate::doc::classify_document_with(text, |line| interp_ref.hook_classify_line(line))
    };
    let mut results = Vec::new();
    let mut errors = Vec::new();

    let mut lines: Vec<(usize, &str, bool)> = Vec::new();
    for cl in &classified {
        match cl.kind {
            LineKind::Cordial => lines.push((cl.index, &cl.content, false)),
            LineKind::Eval => lines.push((cl.index, &cl.content, true)),
            LineKind::Comment | LineKind::Markdown => {}
        }
    }

    let interp_results = interp::interpret_document_with(interp, &lines);
    for ir in interp_results {
        let fmt = match ir.format {
            interp::EvalFormat::Inline => "inline",
            interp::EvalFormat::Table => "table",
            interp::EvalFormat::Tree => "tree",
        };
        match ir.value {
            Some(interp::Value::Error(e)) => {
                errors.push(EvalError { line: ir.line, error: e, span: ir.span });
            }
            Some(v) => {
                let s = render_result(interp, &v, &ir.format);
                if !s.is_empty() {
                    results.push(EvalResult { line: ir.line, result: s, format: fmt.to_string() });
                }
            }
            None => {}
        }
    }

    DocumentResult { results, errors }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DeckHook;

    impl interp::InterpreterHook for DeckHook {
        fn name(&self) -> &str { "deck_hook" }

        fn try_call(&self, _i: &mut interp::Interpreter, name: &str, _args: &[interp::Expr], _depth: u32)
            -> Option<Result<interp::Value, String>>
        {
            (name == "deck").then(|| {
                Ok(interp::Value::Extern(interp::ExternHandle { kind: "Deck".into(), id: 1 }))
            })
        }

        fn display_extern(&self, h: &interp::ExternHandle, fmt: interp::DisplayFormat)
            -> Option<interp::Value>
        {
            if h.kind != "Deck" {
                return None;
            }
            let cell = |s: &str| interp::Value::Str(s.to_string());
            match fmt {
                interp::DisplayFormat::Table => Some(interp::Value::Array(vec![
                    interp::Value::Array(vec![cell("pin"), cell("net")]),
                    interp::Value::Array(vec![cell("1"), cell("gnd")]),
                ])),
                interp::DisplayFormat::Tree => Some(interp::Value::Array(vec![cell("pin"), cell("net")])),
                interp::DisplayFormat::Inline => Some(cell("deck of 1")),
            }
        }
    }

    fn deck_document(src: &str) -> DocumentResult {
        let mut interp = interp::Interpreter::new();
        interp.register_hook(std::rc::Rc::new(DeckHook)).unwrap();
        evaluate_document_with_interp(&mut interp, src)
    }

    #[test]
    fn a_host_object_prints_through_its_hook_inline() {
        let doc = deck_document("/= deck()");
        assert_eq!(doc.results[0].format, "inline");
        assert_eq!(doc.results[0].result, "deck of 1");
    }

    #[test]
    fn a_host_object_becomes_rows_under_the_table_marker() {
        let doc = deck_document("/=| deck()");
        assert_eq!(doc.results[0].format, "table");
        assert_eq!(doc.results[0].result, r#"[["pin","net"],["1","gnd"]]"#);
    }

    #[test]
    fn a_host_object_becomes_nodes_under_the_tree_marker() {
        let doc = deck_document("/=\\ deck()");
        assert_eq!(doc.results[0].format, "tree");
        assert_eq!(doc.results[0].result, r#"["pin","net"]"#);
    }

    #[test]
    fn a_hookless_document_still_prints_a_handle_as_itself() {
        let doc = evaluate_document("/= 1 + 1");
        assert_eq!(doc.results[0].result, "2");
    }

    #[test]
    fn simple_eval() {
        let result = evaluate_line("2 + 3").unwrap();
        assert_eq!(result, "5");
    }

    #[test]
    fn eval_with_variables() {
        let doc = "let a = 5\nlet b = 3\n/= a + b";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "8");
        assert_eq!(result.results[0].line, 2);
    }

    #[test]
    fn eval_with_markdown() {
        let doc = "# Title\nlet val = 10\nSome text\n/= val * 2";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "20");
    }

    #[test]
    fn eval_trig() {
        let result = evaluate_line("sin(0)").unwrap();
        assert_eq!(result, "0");
    }

    #[test]
    fn eval_function_def() {
        let doc = "f(a) = a * a\n/= f(5)";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "25");
    }

    #[test]
    fn multiple_evals() {
        let doc = "let a = 3\n/= a\nlet b = 7\n/= a + b";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 2);
        assert_eq!(result.results[0].result, "3");
        assert_eq!(result.results[1].result, "10");
    }

    #[test]
    fn format_integer() {
        assert_eq!(format_value(42.0), "42");
    }

    #[test]
    fn format_float() {
        let s = format_value(4.25);
        assert!(s.starts_with("4.25"));
    }

    #[test]
    fn eval_x_plus_5() {
        let doc = "let x = 10\n/= x + 5";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "15");
    }

    #[test]
    fn eval_string_concat() {
        let doc = "let x = \"hello\"\nlet y = \"world\"\n/= x + \" \" + y";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "hello world");
    }

    #[test]
    fn eval_booleans() {
        let doc = "let x = true\n/= x\n/= 1 > 0";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 2);
        assert_eq!(result.results[0].result, "true");
        assert_eq!(result.results[1].result, "true");
    }

    #[test]
    fn eval_while_loop() {
        let doc = "let i = 0\nlet sum = 0\nwhile (i < 10) {\n    sum = sum + i\n    i = i + 1\n}\n/= sum";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "45");
    }

    #[test]
    fn eval_fn_block() {
        let doc = "fn add(a, b) {\n    a + b\n}\n/= add(3, 4)";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "7");
    }

    #[test]
    fn eval_type_annotation_int_lossy_rejected() {
        let doc = "let x: int = 3.7\n/= x";
        let result = evaluate_document(doc);
        assert!(!result.errors.is_empty(), "should error on lossy int");
    }

    #[test]
    fn eval_type_annotation_int_exact_accepted() {
        let doc = "let x: int = 3.0\n/= x";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "3");
    }

    #[test]
    fn eval_type_annotation_bool_error() {
        let doc = "let x: bool = 2\n/= x";
        let result = evaluate_document(doc);
        assert!(!result.errors.is_empty());
        let msg = &result.errors[0].error;
        assert!(
            msg.contains("clean conversion") || msg.contains("cannot bind"),
            "expected clean-conversion error, got: {}", msg
        );
    }

    #[test]
    fn eval_array() {
        let doc = "let arr = [1, \"two\", true]\n/= arr";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "[1, \"two\", true]");
    }

    #[test]
    fn eval_error_recovery() {
        let doc = "let x = undefined_var\nlet y = 5\n/= y";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "5");
        assert!(!result.errors.is_empty());
    }

    #[test]
    fn eval_mixed_markdown_and_code() {
        let doc = "# Notes\nlet x = 10\nSome text here\nwhile (x > 0) {\n    x = x - 1\n}\n/= x";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "0");
    }

    #[test]
    fn eval_if_else() {
        let doc = "let x = 10\nif (x > 5) {\n    x = 1\n} else {\n    x = 0\n}\n/= x";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "1");
    }

    #[test]
    fn eval_for_loop() {
        let doc = "let sum = 0\nfor i in [1, 2, 3] {\n    sum = sum + i\n}\n/= sum";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "6");
    }

    #[test]
    fn eval_array_index() {
        let doc = "let arr = [10, 20, 30]\n/= arr[1]";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "20");
    }

    #[test]
    fn eval_fn_return() {
        let doc = "fn max(a, b) {\n    if (a > b) {\n        return a\n    }\n    return b\n}\n/= max(3, 7)";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].result, "7");
    }

    #[test]
    fn eval_table_format() {
        let doc = "let data = [[\"Name\", \"Age\"], [\"Alice\", 30], [\"Bob\", 25]]\n/=| data";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].format, "table");
        let parsed: Vec<Vec<String>> = serde_json::from_str(&result.results[0].result).unwrap();
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0], vec!["Name", "Age"]);
    }

    #[test]
    fn eval_tree_format() {
        let doc = "let tree = [1, [2, 3], [4, [5]]]\n/=\\ tree";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].format, "tree");
        let parsed: serde_json::Value = serde_json::from_str(&result.results[0].result).unwrap();
        assert!(parsed.is_array());
    }

    #[test]
    fn eval_inline_format_default() {
        let doc = "let x = 42\n/= x";
        let result = evaluate_document(doc);
        assert_eq!(result.results[0].format, "inline");
    }

    #[test]
    fn eval_table_flat_array() {
        let doc = "/=| [1, 2, 3]";
        let result = evaluate_document(doc);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].format, "table");
    }

    #[test]
    fn eval_document_json_has_format() {
        let doc = "let x = 42\n/= x\n/=| [[1, 2], [3, 4]]";
        let result = evaluate_document(doc);
        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("\"format\":\"inline\""));
        assert!(json.contains("\"format\":\"table\""));
    }

    #[test]
    fn module_eval_use_imports_binding() {
        let sources = vec![
            ModuleSource { name: "root".into(), text: "let pi = 3.14".into(), is_root: true },
            ModuleSource { name: "math".into(), text: "fn double(x) {\n    x * 2\n}".into(), is_root: false },
            ModuleSource { name: "main".into(), text: "use math\n/= double(pi)".into(), is_root: false },
        ];
        let results = evaluate_modules(&sources);
        assert_eq!(results.len(), 3);
        let main_result = results.iter().find(|r| r.name == "main").unwrap();
        assert_eq!(main_result.doc_result.results.len(), 1);
        assert_eq!(main_result.doc_result.results[0].result, "6.28");
    }

    #[test]
    fn module_eval_root_auto_imported() {
        let sources = vec![
            ModuleSource { name: "root".into(), text: "let x = 5".into(), is_root: true },
            ModuleSource { name: "child".into(), text: "/= x".into(), is_root: false },
        ];
        let results = evaluate_modules(&sources);
        let child = results.iter().find(|r| r.name == "child").unwrap();
        assert_eq!(child.doc_result.results.len(), 1);
        assert_eq!(child.doc_result.results[0].result, "5");
    }

    #[test]
    fn module_eval_without_use_no_access() {
        let sources = vec![
            ModuleSource { name: "root".into(), text: "".into(), is_root: true },
            ModuleSource { name: "a".into(), text: "let secret = 42".into(), is_root: false },
            ModuleSource { name: "b".into(), text: "/= secret".into(), is_root: false },
        ];
        let results = evaluate_modules(&sources);
        let b = results.iter().find(|r| r.name == "b").unwrap();
        assert_eq!(b.doc_result.errors.len(), 1);
        assert!(b.doc_result.errors[0].error.contains("undefined"));
    }

    #[test]
    fn module_eval_use_specific_item() {
        let sources = vec![
            ModuleSource { name: "root".into(), text: "".into(), is_root: true },
            ModuleSource { name: "math".into(), text: "let a = 1\nlet b = 2".into(), is_root: false },
            ModuleSource { name: "main".into(), text: "use math::a\n/= a".into(), is_root: false },
        ];
        let results = evaluate_modules(&sources);
        let main = results.iter().find(|r| r.name == "main").unwrap();
        assert_eq!(main.doc_result.results.len(), 1);
        assert_eq!(main.doc_result.results[0].result, "1");
    }

    #[test]
    fn module_eval_failed_use_no_error() {
        let sources = vec![
            ModuleSource { name: "root".into(), text: "".into(), is_root: true },
            ModuleSource { name: "main".into(), text: "use nonexistent\nlet x = 1\n/= x".into(), is_root: false },
        ];
        let results = evaluate_modules(&sources);
        let main = results.iter().find(|r| r.name == "main").unwrap();
        assert!(main.doc_result.errors.is_empty());
        assert_eq!(main.doc_result.results[0].result, "1");
    }

    #[test]
    fn module_eval_cycle_handled() {
        let sources = vec![
            ModuleSource { name: "root".into(), text: "".into(), is_root: true },
            ModuleSource { name: "a".into(), text: "use b\nlet x = 1".into(), is_root: false },
            ModuleSource { name: "b".into(), text: "use a\nlet y = 2".into(), is_root: false },
        ];
        let results = evaluate_modules(&sources);
        assert_eq!(results.len(), 3);
    }
}
