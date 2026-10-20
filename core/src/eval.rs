use serde::Serialize;
use crate::doc::LineKind;
use crate::interp;

#[derive(Debug, Clone, Serialize)]
pub struct EvalResult {
    pub line: usize,
    pub result: String,
    pub format: String,
    pub source: Option<String>,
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
    interp.set_limits(interp::limits::Limits::EDITOR);
    evaluate_document_with_interp(&mut interp, text)
}

fn render_result(interp: &interp::Interpreter, v: &interp::Value, format: &interp::EvalFormat) -> String {
    match format {
        interp::EvalFormat::Table => {
            value_to_table_json(&interp.render_value(v, interp::DisplayFormat::Table), interp.notation())
        }
        interp::EvalFormat::Tree => serde_json::to_string(&interp.render_tree(v))
            .expect("a tree is strings, lists and flags, which always serialise"),
        interp::EvalFormat::Inline | interp::EvalFormat::Doc => {
            interp.display_value(v, interp::DisplayFormat::Inline)
        }
    }
}

fn data_fields(val: &interp::Value) -> Option<Vec<(String, interp::Value)>> {
    match val {
        interp::Value::Struct(map) => Some(
            map.borrow()
                .iter()
                .filter(|(k, _)| k.as_str() != interp::TYPE_TAG)
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        ),
        _ => None,
    }
}

fn cells_of(val: &interp::Value, notation: interp::Notation) -> Vec<String> {
    match val {
        interp::Value::Array(items) => items.iter().map(|c| c.shown(notation)).collect(),
        other => match data_fields(other) {
            Some(fields) => fields.iter().map(|(_, v)| v.shown(notation)).collect(),
            None => vec![other.shown(notation)],
        },
    }
}

fn column_names(values: &[interp::Value]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for v in values {
        for (k, _) in data_fields(v).into_iter().flatten() {
            if !names.contains(&k) {
                names.push(k);
            }
        }
    }
    names
}

fn row_for(keyed: Option<&str>, val: &interp::Value, columns: &[String], notation: interp::Notation) -> Vec<String> {
    let mut row: Vec<String> = keyed.map(|k| vec![k.to_string()]).unwrap_or_default();
    match data_fields(val) {
        Some(fields) if !columns.is_empty() => {
            for name in columns {
                let cell = fields.iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.shown(notation))
                    .unwrap_or_default();
                row.push(cell);
            }
        }
        _ => row.extend(cells_of(val, notation)),
    }
    row
}

fn value_to_table_json(val: &interp::Value, notation: interp::Notation) -> String {
    let table: Vec<Vec<String>> = match val {
        interp::Value::Array(rows) => {
            let columns = column_names(rows);
            let mut out: Vec<Vec<String>> = Vec::new();
            if !columns.is_empty() {
                out.push(columns.clone());
            }
            out.extend(rows.iter().map(|row| row_for(None, row, &columns, notation)));
            out
        }
        _ => match data_fields(val) {
            Some(fields) => {
                let nested: Vec<interp::Value> = fields.iter().map(|(_, v)| v.clone()).collect();
                let columns = column_names(&nested);
                let mut out: Vec<Vec<String>> = Vec::new();
                if !columns.is_empty() {
                    let mut header = vec![String::new()];
                    header.extend(columns.iter().cloned());
                    out.push(header);
                }
                out.extend(
                    fields.iter().map(|(k, v)| row_for(Some(k), v, &columns, notation)),
                );
                out
            }
            None => return val.shown(notation),
        },
    };
    serde_json::to_string(&table).unwrap_or_else(|_| val.shown(notation))
}

pub fn evaluate_line(text: &str) -> Result<String, String> {
    let mut interp = interp::Interpreter::new();
    interp.set_limits(interp::limits::Limits::EDITOR);
    match interp.eval(text) {
        Ok(v) => Ok(v.display()),
        Err(_) => {
            // cord-expr/cord-trig fallback path
            let graph = cord_expr::parse_expr(text)?;
            let val = cord_trig::eval::evaluate(&graph, 0.0, 0.0, 0.0);
            Ok(interp::format_number(val))
        }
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
            if let Some(&dep_idx) = name_to_idx.get(decl.root()) && dep_idx != i {
                dependents[dep_idx].push(i);
                in_degree[i] += 1;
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
        interp.set_limits(interp::limits::Limits::EDITOR);

        if !source.is_root && let Some(ref root_exp) = root_exports {
            interp.import_all(root_exp);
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
            LineKind::Cordial | LineKind::Doc => lines.push((cl.index, &cl.content, false)),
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
            interp::EvalFormat::Doc => "doc",
        };
        match ir.value {
            Some(interp::Value::Error(e)) => {
                errors.push(EvalError { line: ir.line, error: e, span: ir.span });
            }
            Some(v) => {
                let s = render_result(interp, &v, &ir.format);
                if !s.is_empty() {
                    results.push(EvalResult {
                        line: ir.line,
                        result: s,
                        format: fmt.to_string(),
                        source: interp::value_source(&v),
                    });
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
        assert_eq!(doc.results[0].result, r#"{"nodes":[{"label":"\"pin\""},{"label":"\"net\""}]}"#);
    }

    #[test]
    fn a_hookless_document_still_prints_a_handle_as_itself() {
        let doc = evaluate_document("/= 1 + 1");
        assert_eq!(doc.results[0].result, "2");
    }

    #[test]
    fn a_document_evaluated_through_core_stops_at_the_editors_loop_limit() {
        let errors = |doc: &str| evaluate_document(doc).errors.into_iter().map(|e| e.error).collect::<Vec<String>>();
        assert_eq!([errors("let k = 0\nwhile (k < 10) {\n    k = k + 1\n}"), errors("while (1 < 2) {\n}")], [Vec::<String>::new(), vec!["loop exceeded 1000000 iterations".to_string()]]);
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
    fn spice_shows_every_number_with_its_metric_prefix_and_without_it_in_full() {
        let lines = "let MU_0: f64 = 4.0 * pi * 1e-7;\n/= MU_0\nlet EPS_0: f64 = 8.854187812e-12;\n/= EPS_0\n/= 5000\n/= [0.002, 3]";
        let shown = |doc: &str| evaluate_document(doc).results.into_iter().map(|r| r.result).collect::<Vec<String>>();
        assert_eq!(shown(&format!("enable spice\n{lines}")), ["1.2566370614µ", "8.854187812p", "5k", "[2m, 3]"]);
        assert_eq!(shown(lines), ["0.000001256637061", "0.000000000008854187812", "5000", "[0.002, 3]"]);
    }

    #[test]
    fn scinote_shows_every_number_in_scientific_notation_ahead_of_spice() {
        let lines = "/= 8.854187812e-12\n/= 5000\n/= 0\n/= [0.002, 3]\n/=| [[5000, 0.002]]";
        let shown = |doc: &str| evaluate_document(doc).results.into_iter().map(|r| r.result).collect::<Vec<String>>();
        let scientific = ["8.854187812e-12", "5e3", "0", "[2e-3, 3e0]", r#"[["5e3","2e-3"]]"#];
        assert_eq!(shown(&format!("enable scinote\nenable spice\n{lines}\n/= 2.2nF")), [&scientific[..], &["2.2e-9F"]].concat());
        assert_eq!(shown(&format!("enable enote\n{lines}")), scientific);
        assert_eq!(shown(&format!("enable spice\n{lines}")), ["8.854187812p", "5k", "0", "[2m, 3]", r#"[["5k","2m"]]"#]);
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
    fn eval_unit_annotation_needs_an_opt_in() {
        let doc = "let c: F = 22\n/= c";
        let result = evaluate_document(doc);
        assert!(!result.errors.is_empty(), "F is not a type and units were never asked for");
        assert!(
            result.errors[0].error.contains("unknown type"),
            "got: {}", result.errors[0].error
        );
    }

    #[test]
    fn eval_unit_annotation_works_under_use_spice() {
        let doc = "enable spice\nlet c: F = 22\n/= c";
        let result = evaluate_document(doc);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(result.results[0].result, "22F");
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
    fn a_keyed_struct_is_a_tree_of_its_fields() {
        let doc = "let r = {low: {ok: false, m: 0}, required: \"wide\", wide: {ok: true, m: 2}}\n/=\\ r";
        let result = evaluate_document(doc);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let parsed: interp::Tree = serde_json::from_str(&result.results[0].result).unwrap();
        let field = |key: &str, label: &str, role: interp::Role| {
            interp::TreeNode::new(label).role(role).keyed(key)
        };
        let object = |children| interp::TreeNode::new("{object}").role(interp::Role::Muted).with_children(children);
        assert_eq!(
            parsed.nodes,
            vec![object(vec![
                object(vec![field("m", "0", interp::Role::Number), field("ok", "false", interp::Role::Plain)])
                    .keyed("low"),
                field("required", "\"wide\"", interp::Role::Plain),
                object(vec![field("m", "2", interp::Role::Number), field("ok", "true", interp::Role::Plain)])
                    .keyed("wide"),
            ])]
        );
    }

    #[test]
    fn a_keyed_struct_of_structs_is_a_matrix() {
        let doc = "let r = {low: {ok: false, m: 0}, wide: {ok: true, m: 2}}\n/=| r";
        let result = evaluate_document(doc);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let rows: Vec<Vec<String>> = serde_json::from_str(&result.results[0].result).unwrap();
        assert_eq!(rows[0], vec!["", "m", "ok"]);
        assert_eq!(rows[1], vec!["low", "0", "false"]);
        assert_eq!(rows[2], vec!["wide", "2", "true"]);
    }

    #[test]
    fn a_scalar_beside_nested_keys_keeps_its_row() {
        let doc = "let r = {low: {ok: false, m: 0}, required: \"wide\"}\n/=| r";
        let result = evaluate_document(doc);
        let rows: Vec<Vec<String>> = serde_json::from_str(&result.results[0].result).unwrap();
        assert_eq!(rows[0], vec!["", "m", "ok"]);
        assert_eq!(rows[2], vec!["required", "wide"]);
    }

    #[test]
    fn a_flat_struct_is_a_key_value_table() {
        let doc = "let r = {a: 1, b: 2}\n/=| r";
        let result = evaluate_document(doc);
        let rows: Vec<Vec<String>> = serde_json::from_str(&result.results[0].result).unwrap();
        assert_eq!(rows, vec![vec!["a", "1"], vec!["b", "2"]]);
    }

    #[test]
    fn an_array_of_structs_is_a_table_with_a_header() {
        let doc = "let rows = [{name: \"a\", n: 1}, {name: \"b\", n: 2}]\n/=| rows";
        let result = evaluate_document(doc);
        let rows: Vec<Vec<String>> = serde_json::from_str(&result.results[0].result).unwrap();
        assert_eq!(rows[0], vec!["n", "name"]);
        assert_eq!(rows[1], vec!["1", "a"]);
        assert_eq!(rows[2], vec!["2", "b"]);
    }

    #[test]
    fn a_declared_struct_keeps_its_name_in_the_tree() {
        let doc = "Struct Point { x, y }\nlet p: Point = {x: 1, y: 2}\n/=\\ p";
        let result = evaluate_document(doc);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let parsed: interp::Tree = serde_json::from_str(&result.results[0].result).unwrap();
        assert_eq!(parsed.nodes[0].label, "Point");
    }

    #[test]
    fn a_declared_struct_does_not_show_its_tag_as_a_column() {
        let doc = "Struct Point { x, y }\nlet p: Point = {x: 1, y: 2}\n/=| p";
        let result = evaluate_document(doc);
        let rows: Vec<Vec<String>> = serde_json::from_str(&result.results[0].result).unwrap();
        assert_eq!(rows, vec![vec!["x", "1"], vec!["y", "2"]]);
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
        let parsed: interp::Tree = serde_json::from_str(&result.results[0].result).unwrap();
        assert_eq!(parsed.nodes.len(), 3);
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

#[cfg(test)]
mod number_tower_directives {
    use super::*;

    fn first_value(doc: &str) -> String {
        let result = evaluate_document(doc);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        result.results[0].result.clone()
    }

    #[test]
    fn use_complex_enables_the_pair_operator() {
        assert_eq!(first_value("enable complex\n/= 1;;6"), "1+6i");
    }

    #[test]
    fn use_dashu_and_use_bignum_enable_the_same_tower() {
        assert_eq!(first_value("enable bignum\n/= 1;;6"), "1+6i");
        assert_eq!(first_value("enable bignum\n/= 2^70"), "1180591620717411303424");
    }

    #[test]
    fn a_complex_annotation_binds_i_for_its_own_expression() {
        assert_eq!(first_value("enable complex\nlet z: complex = 1+6i\n/= z"), "1+6i");
    }

    #[test]
    fn i_stays_an_ordinary_name_outside_a_complex_annotation() {
        let result = evaluate_document("enable complex\n/= 1+6i");
        assert!(
            result.errors[0].error.contains("undefined variable 'i'"),
            "{}", result.errors[0].error
        );
    }

    #[test]
    fn the_directive_survives_other_directives_and_blank_lines() {
        assert_eq!(first_value("enable spice\nenable complex\n\n/= 1;;6"), "1+6i");
    }

    #[test]
    fn a_negative_square_root_lifts_into_the_complex_plane() {
        assert_eq!(first_value("enable complex\n/= sqrt(-4)"), "2i");
    }

    #[test]
    fn the_pair_operator_needs_no_directive() {
        assert_eq!(first_value("/= 1;;6"), "1+6i");

        let constructor = evaluate_document("/= complex(1, 6)");
        assert_eq!(
            constructor.errors[0].error,
            "complex() needs the number tower — add `enable bignum` (or `enable complex`) first"
        );
    }
}

#[cfg(test)]
mod extracted_source_round_trips {
    use super::*;

    fn source_of(doc: &str) -> String {
        let result = evaluate_document(doc);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        result.results[0].source.clone().expect("value has a source form")
    }

    fn round_trip(doc: &str, prelude: &str) -> String {
        let source = source_of(doc);
        let back = format!("{prelude}let extracted = {source}\n/= extracted");
        let result = evaluate_document(&back);
        assert!(result.errors.is_empty(), "{}: {:?}", source, result.errors);
        result.results[0].result.clone()
    }

    #[test]
    fn a_complex_extracts_as_the_pair_form() {
        assert_eq!(source_of("enable complex\n/= 1;;6"), "1;;6");
        assert_eq!(round_trip("enable complex\n/= 1;;6", "enable complex\n"), "1+6i");
    }

    #[test]
    fn a_lifted_complex_extracts_as_the_pair_form() {
        assert_eq!(round_trip("enable complex\n/= sqrt(-16)", "enable complex\n"), "4i");
    }

    #[test]
    fn a_unit_value_extracts_with_its_unit() {
        assert_eq!(round_trip("enable spice\n/= 22nF", "enable spice\n"), "22nF");
    }

    #[test]
    fn plain_values_extract_unchanged() {
        assert_eq!(round_trip("/= 2 + 3", ""), "5");
        assert_eq!(round_trip("/= [1, 2, 3]", ""), "[1, 2, 3]");
        assert_eq!(round_trip("/= \"hi\"", ""), "hi");
    }

    #[test]
    fn an_exact_rational_extracts_exactly() {
        assert_eq!(round_trip("enable bignum\n/= rational(1, 3)", "enable bignum\n"), "1/3");
    }
}

#[cfg(test)]
mod exact_literals_under_spice {
    use super::*;

    const HUGE: &str = "5357238752847682476248765824764276247682748672586245";

    fn value(doc: &str) -> String {
        let result = evaluate_document(doc);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        result.results[0].result.clone()
    }

    #[test]
    fn a_big_literal_stays_exact_with_spice_enabled() {
        assert_eq!(value(&format!("enable spice\nenable bignum\n/= {HUGE}")), HUGE);
    }

    #[test]
    fn a_big_literal_stays_exact_under_a_bignum_annotation() {
        assert_eq!(
            value(&format!("enable spice\nenable bignum\nlet b: bignum = {HUGE}\n/= b")),
            HUGE
        );
    }

    #[test]
    fn use_complex_carries_the_same_exactness() {
        assert_eq!(value(&format!("enable spice\nenable complex\n/= {HUGE}")), HUGE);
    }

    #[test]
    fn spice_suffixes_still_win_over_exact_lexing() {
        assert_eq!(value("enable spice\nenable bignum\n/= 22nF"), "22nF");
        assert_eq!(value("enable spice\nenable bignum\n/= 1F + 2F"), "3F");
    }

    #[test]
    fn a_big_literal_is_exact_without_the_directive() {
        assert_eq!(value(&format!("enable spice\n/= {HUGE}")), HUGE);
    }

    #[test]
    fn a_big_literal_is_refused_under_enable_f64() {
        let result = evaluate_document(&format!("enable spice\nenable f64\n/= {HUGE}"));
        let errors: Vec<&str> = result.errors.iter().map(|e| e.error.as_str()).collect();
        assert_eq!(errors, ["integer literal exceeds f64 precision — add `enable bignum` for exact bignums"]);
    }
}

#[cfg(test)]
mod units_carry_exact_magnitudes {
    use super::*;

    const HUGE: &str = "5357238752847682476248765824764276247682748672586245";

    fn value(doc: &str) -> String {
        let result = evaluate_document(doc);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        result.results[0].result.clone()
    }

    #[test]
    fn a_unit_annotation_accepts_a_bignum() {
        assert_eq!(value("enable spice\nenable bignum\nlet x: F = big(5)\n/= x"), "5F");
    }

    #[test]
    fn a_unit_annotation_accepts_a_huge_literal_exactly() {
        assert_eq!(
            value(&format!("enable spice\nenable bignum\nlet x: F = {HUGE}\n/= x")),
            format!("{HUGE}F")
        );
    }

    #[test]
    fn a_unit_annotation_accepts_a_rational() {
        assert_eq!(value("enable spice\nenable bignum\nlet x: Hz = rational(1,3)\n/= x"), "1/3 Hz");
    }

    #[test]
    fn exact_arithmetic_keeps_its_unit() {
        assert_eq!(value("enable spice\nenable bignum\n/= big(5) * 1F"), "5F");
        assert_eq!(value("enable spice\nenable bignum\nlet a: F = big(2)\nlet b: F = big(3)\n/= a + b"), "5F");
    }

    #[test]
    fn an_exact_quantity_stays_exact_through_arithmetic() {
        let doc = format!("enable spice\nenable bignum\nlet x: F = {HUGE}\n/= x + big(1)");
        let expected = "5357238752847682476248765824764276247682748672586246F";
        assert_eq!(value(&doc), expected);
    }

    #[test]
    fn float_magnitudes_still_render_with_si_prefixes() {
        assert_eq!(value("enable spice\n/= 100nF"), "100nF");
        assert_eq!(value("enable spice\n/= 2500nF"), "2.5µF");
    }

    #[test]
    fn an_exact_quantity_round_trips_through_its_source_form() {
        let doc = "enable spice\nenable bignum\nlet x: F = big(5)\n/= x";
        let source = evaluate_document(doc).results[0].source.clone().expect("source form");
        assert_eq!(source, "5F");
    }
}

#[cfg(test)]
mod unit_spacing {
    use super::*;

    fn value(doc: &str) -> String {
        let result = evaluate_document(doc);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        result.results[0].result.clone()
    }

    #[test]
    fn an_exact_integer_glues_to_a_plain_unit() {
        assert_eq!(value("enable spice\nenable bignum\nlet x: m = big(7)\n/= x"), "7m");
    }

    #[test]
    fn a_ratio_keeps_the_unit_readable() {
        assert_eq!(value("enable spice\nenable bignum\nlet r: Hz = rational(1,3)\n/= r"), "1/3 Hz");
    }

    #[test]
    fn complex_impedance_reads_as_a_quantity() {
        assert_eq!(value("enable spice\nenable complex\nlet z: ohm = 3;;4\n/= z"), "3+4i ohm");
        assert_eq!(value("enable spice\nenable complex\nlet z: ohm = 3;;4\n/= z + z"), "6+8i ohm");
    }

    #[test]
    fn a_compound_unit_still_separates() {
        let doc = "enable spice\nenable bignum\nlet a: F = big(2)\nlet b: H = big(3)\n/= a * b";
        assert_eq!(value(doc), "6 F·H");
    }

    #[test]
    fn only_an_exact_integer_has_a_unit_literal_form() {
        let ints = evaluate_document("enable spice\nenable bignum\nlet x: F = big(5)\n/= x");
        assert_eq!(ints.results[0].source.as_deref(), Some("5F"));
        let ratio = evaluate_document("enable spice\nenable bignum\nlet r: Hz = rational(1,3)\n/= r");
        assert_eq!(ratio.results[0].source, None);
    }
}

#[cfg(test)]
mod complex_quantities {
    use super::*;

    fn value(doc: &str) -> String {
        let full = format!("enable spice\nenable complex\n{doc}");
        let result = evaluate_document(&full);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        result.results[0].result.clone()
    }

    #[test]
    fn multiplying_impedances_squares_the_unit() {
        assert_eq!(value("let z: ohm = 3;;4\n/= z * z"), "-7+24i ohm²");
    }

    #[test]
    fn dividing_like_quantities_cancels_the_unit() {
        assert_eq!(value("let z: ohm = 3;;4\n/= z / z"), "1");
    }

    #[test]
    fn scaling_keeps_the_unit() {
        assert_eq!(value("let z: ohm = 3;;4\n/= z * 2"), "6+8i ohm");
    }

    #[test]
    fn ohms_law_composes_the_units() {
        let doc = "let i: A = 2;;0\nlet z: ohm = 3;;4\n/= i * z";
        assert_eq!(value(doc), "6+8i A·ohm");
    }

    #[test]
    fn subtracting_to_zero_keeps_the_unit() {
        assert_eq!(value("let z: ohm = 3;;4\n/= z - z"), "0 ohm");
    }

    #[test]
    fn the_parts_of_a_quantity_carry_its_unit() {
        assert_eq!(value("let z: ohm = 3;;4\n/= z.re"), "3ohm");
        assert_eq!(value("let z: ohm = 3;;4\n/= z.im"), "4ohm");
    }

    #[test]
    fn an_unqualified_complex_still_splits() {
        assert_eq!(value("/= (3;;4).re"), "3");
        assert_eq!(value("/= (3;;4).im"), "4");
    }
}
