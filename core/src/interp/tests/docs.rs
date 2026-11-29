use std::rc::Rc;

use crate::eval::{evaluate_document, evaluate_document_with_interp, DocumentResult};
use crate::interp::{Interpreter, InterpreterHook};

fn last_line(doc: DocumentResult) -> Result<String, String> {
    if let Some(err) = doc.errors.last() {
        return Err(err.error.clone());
    }
    doc.results
        .last()
        .map(|r| r.result.clone())
        .ok_or_else(|| "nothing was shown".to_string())
}

fn shows(src: &str, wanted: &str) -> Result<(), String> {
    match last_line(evaluate_document(src)) {
        Ok(got) if got == wanted => Ok(()),
        Ok(got) => Err(format!("{src:?} showed {got:?}, wanted {wanted:?}")),
        Err(e) => Err(format!("{src:?} failed with {e:?}, wanted {wanted:?}")),
    }
}

fn fails(src: &str, wanted: &str) -> Result<(), String> {
    match last_line(evaluate_document(src)) {
        Err(e) if e == wanted => Ok(()),
        Err(e) => Err(format!("{src:?} failed with {e:?}, wanted it to fail with {wanted:?}")),
        Ok(got) => Err(format!("{src:?} showed {got:?}, wanted it to fail with {wanted:?}")),
    }
}

mod a_user_function_shows_its_page {
    use super::*;


    #[test]
    fn a_doc_after_the_signature_describes_the_function() {
        shows(
            concat!("fn twice(n) ", r"\\ doubles n \\", " {\n    n * 2\n}\n/= twice"),
            "fn twice(n) -> value\n\ndoubles n\n\nArguments\n  n  any\n\nReturns\n  any",
        )
        .expect("a doc after the closing parenthesis follows the function itself");
    }

    #[test]
    fn a_multiline_doc_after_the_signature_describes_the_function() {
        let source = concat!("fn twice(n) ", r"\\\ doubles n", "\n", r"and nothing else \\\", " {\n    n * 2\n}\n/= twice");
        shows(source, "fn twice(n) -> value\n\ndoubles n\nand nothing else\n\nArguments\n  n  any\n\nReturns\n  any")
            .expect("the multi-line form describes the function the same way");
    }

    #[test]
    fn a_doc_above_the_definition_wins_over_the_one_after_the_signature() {
        let source = concat!("/// From above.\nfn twice(n) ", r"\\ after \\", " {\n    n * 2\n}\n/= twice");
        shows(source, "fn twice(n) -> value\n\nFrom above.\n\nArguments\n  n  any\n\nReturns\n  any")
            .expect("`///` documents the definition below it, and the inline doc adds nothing to it");
    }

    #[test]
    fn a_body_ending_in_an_expression_hands_back_a_value() {
        shows(
            "fn sub(x, y) {x - y}\n/= sub",
            "fn sub(x, y) -> value\n\nArguments\n  x  any\n  y  any\n\nReturns\n  any",
        )
        .expect("the last statement is an expression");
    }

    #[test]
    fn a_body_ending_in_a_binding_hands_back_void() {
        shows("fn note(x) {\n    let d = x\n}\n/= note", "fn note(x) -> void\n\nArguments\n  x  any\n\nReturns\n  void")
            .expect("a binding hands nothing back");
    }

    #[test]
    fn declared_types_are_shown_as_written() {
        shows(
            "fn add(a: int, b) -> int {\n    a + b\n}\n/= add",
            "fn add(a: int, b) -> int\n\nArguments\n  a  int\n  b  any\n\nReturns\n  int",
        )
        .expect("declared types come from the definition, and an undeclared argument shows what it was inferred to be");
    }

    #[test]
    fn a_return_inside_a_loop_hands_back_a_value() {
        shows(
            "fn first(xs) {\n    for x in xs {\n        return x\n    }\n    let none = 0\n}\n/= first",
            "fn first(xs) -> value\n\nArguments\n  xs  any\n\nReturns\n  any",
        )
        .expect("a return anywhere in the body hands a value back");
    }

    #[test]
    fn the_shorthand_form_has_a_page_too() {
        shows("sq(x) = x * x\n/= sq", "fn sq(x) -> value\n\nArguments\n  x  any\n\nReturns\n  any")
            .expect("`name(x) = ...` defines a function");
    }

    #[test]
    fn a_user_function_answers_before_the_builtin_it_shadows() {
        shows("fn sqrt(x) {x}\n/= sqrt", "fn sqrt(x) -> value\n\nArguments\n  x  any\n\nReturns\n  x  any")
            .expect("calls go to the user's sqrt, so its page is the one shown");
    }

    #[test]
    fn a_function_without_arguments_says_void() {
        shows("fn zero() {0}\n/= zero", "fn zero() -> value\n\nArguments\n  void\n\nReturns\n  any")
            .expect("an empty argument list reads as void");
    }

    #[test]
    fn the_page_is_marked_as_a_doc() {
        let doc = evaluate_document("fn sub(x, y) {x - y}\n/= sub\n/= sub(5, 2)");
        let formats: Vec<&str> = doc.results.iter().map(|r| r.format.as_str()).collect();
        assert_eq!(formats, vec!["doc", "inline"]);
    }
}

mod a_solved_function_shows_how_it_was_solved {
    use super::*;

    #[test]
    fn a_closed_form_leads_the_page_as_the_function_it_became() {
        shows(
            "fn ohms_pow(I, V) { return I * V }\nlet ohms_volt = solve!(V, ohms_pow)\n/= ohms_volt",
            "fn ohms_volt(ohms_pow, I) {\n    return ohms_pow / I\n}\n\n`ohms_pow` solved for `V`, by Newton's method on each call.\n\nArguments\n  ohms_pow  any\n  I         any\n\nReturns\n  number",
        )
        .expect("the rearranged function is what a solved function is");
    }

    #[test]
    fn without_a_closed_form_the_page_leads_with_the_line_that_made_it() {
        shows(
            "fn f(x) { return x + sin(x) }\nlet g = solve!(x, f)\n/= g",
            "let g = solve!(x, f)\n\n`f` solved for `x`, by Newton's method on each call.\n\nArguments\n  f  any\n\nReturns\n  number",
        )
        .expect("a function the rearrangement cannot solve shows the solve! line that defined it");
    }
}

mod pub_marks_a_definition_public {
    use super::*;

    #[test]
    fn a_public_function_shows_pub_on_its_page() {
        shows("pub fn d(x) {x * 2}\n/= d", "pub fn d(x) -> value\n\nArguments\n  x  any\n\nReturns\n  any")
            .expect("`pub fn` defines the function and records it as public");
    }

    #[test]
    fn a_public_function_still_runs() {
        shows("pub fn d(x) {x * 2}\n/= d(4)", "8").expect("pub changes visibility, not behaviour");
    }

    #[test]
    fn a_public_struct_shows_pub_on_its_page() {
        shows("pub Struct P { x }\n/= P", "pub Struct P { x }\n\nFields\n  x  any").expect("structs take pub too");
    }

    #[test]
    fn a_struct_declared_in_lowercase_is_the_same_struct_and_one_misspelled_is_not() {
        shows("struct P { x }\n/= P", "Struct P { x }\n\nFields\n  x  any").expect("struct declares a struct as Struct does");
        shows("let s = {x: 1}\n/= s is struct", "true").expect("struct names the kind after is");
        fails("strukt P { x }\n/= P", "undefined variable 'P'").expect("a misspelled keyword declares nothing");
    }

    #[test]
    fn a_public_method_inside_impl_is_public() {
        shows(
            "Struct P { x }\nimpl P {\n    pub fn get(self) {\n        self.x\n    }\n}\n/= P::get",
            "pub fn get(self) -> value\n\nArguments\n  self  P\n\nReturns\n  any",
        )
        .expect("a method takes pub the way rust writes it");
    }

    #[test]
    fn redefining_without_pub_makes_it_private_again() {
        shows("pub fn f(x) {x}\nfn f(x) {x}\n/= f", "fn f(x) -> value\n\nArguments\n  x  any\n\nReturns\n  x  any")
            .expect("the newest definition decides");
    }

    #[test]
    fn spit_writes_pub_back() {
        shows("pub fn d(x) { x * 2 }\n/= d.spit()", "pub fn d(x) {\n    return x * 2\n}")
            .expect("source text keeps the visibility");
    }

    #[test]
    fn pub_before_anything_else_is_an_error() {
        assert_eq!(
            Interpreter::new().exec("pub let x = 1").map(|_| ()).map_err(|d| d.to_string()),
            Err("`pub` goes before `fn`, `Struct`, `enum` or `trait`, not Let".to_string()),
        );
    }

    #[test]
    fn a_pub_line_that_defines_nothing_stays_prose() {
        shows("pub let x = 1\n/= 2", "2").expect("only `pub fn`, `pub Struct` and `pub trait` start code");
    }
}

mod a_doc_comment_documents_the_definition_below_it {
    use super::*;

    #[test]
    fn its_text_follows_the_signature() {
        shows(
            "/// Subtracts y from x.\nfn sub(x, y) {x - y}\n/= sub",
            "fn sub(x, y) -> value\n\nSubtracts y from x.\n\nArguments\n  x  any\n  y  any\n\nReturns\n  any",
        )
        .expect("the doc line sits directly above the definition");
    }

    #[test]
    fn prose_between_them_detaches_it() {
        shows(
            "/// Subtracts y from x.\nSome prose here\nfn sub(x, y) {x - y}\n/= sub",
            "fn sub(x, y) -> value\n\nArguments\n  x  any\n  y  any\n\nReturns\n  any",
        )
        .expect("a markdown line between the doc and the definition breaks the link");
    }

    #[test]
    fn several_lines_join_and_keep_their_blank_lines() {
        shows(
            "/// Doubles x.\n///\n/// # Examples\nfn double(x) {\n    x * 2\n}\n/= double",
            "fn double(x) -> value\n\nDoubles x.\n\n# Examples\n\nArguments\n  x  any\n\nReturns\n  any",
        )
        .expect("consecutive doc lines form one markdown body");
    }

    #[test]
    fn redefining_without_a_doc_clears_it() {
        shows("/// Old.\nfn f(x) {x}\nfn f(x) {x}\n/= f", "fn f(x) -> value\n\nArguments\n  x  any\n\nReturns\n  x  any")
            .expect("the newest definition carries no doc");
    }

    #[test]
    fn four_slashes_are_an_ordinary_comment() {
        shows("//// Not a doc.\nfn f(x) {x}\n/= f", "fn f(x) -> value\n\nArguments\n  x  any\n\nReturns\n  x  any")
            .expect("rust reads `////` as a plain comment");
    }

    #[test]
    fn three_slashes_after_code_are_an_ordinary_comment() {
        shows("let five = 5 /// five\n/= five", "5").expect("a doc comment starts its line");
    }

    #[test]
    fn a_doc_with_nothing_below_it_documents_nothing() {
        shows("/// Dangling.\n/= 1 + 1", "2").expect("a dangling doc is dropped without an error");
    }

    #[test]
    fn a_struct_shows_its_fields_and_doc() {
        shows(
            "/// A point.\nStruct Point { x, y: int }\n/= Point",
            "Struct Point { x, y: int }\n\nA point.\n\nFields\n  x  any\n  y  int",
        )
        .expect("a struct name is documented by its declaration");
    }

    #[test]
    fn a_method_is_reached_through_its_type() {
        shows(
            "Struct Point { x }\nimpl Point {\n    /// The x coordinate.\n    fn len(self) {\n        self.x\n    }\n}\n/= Point::len",
            "fn len(self) -> value\n\nThe x coordinate.\n\nArguments\n  self  Point\n\nReturns\n  any",
        )
        .expect("impl methods are documented as Type::method, and self is the type they are on");
    }

    #[test]
    fn a_field_doc_above_or_inline_describes_its_field() {
        shows(
            "Struct Point {\n    /// across\n    x\n    y \\\\ up \\\\\n}\n/= Point",
            "Struct Point { x, y }\n\nFields\n  x  any  across\n  y  any  up",
        )
        .expect("both forms document the field");
    }

    #[test]
    fn a_trait_lists_its_methods_with_their_docs() {
        shows(
            "trait Shape {\n    /// Area enclosed.\n    fn area(self)\n    fn name(self)\n}\n/= Shape",
            "trait Shape { fn area, fn name }\n\nMethods\n  area  Area enclosed.\n  name",
        )
        .expect("a documented method reads its doc and an undocumented one is listed by name");
    }

    #[test]
    fn an_undocumented_field_is_listed_by_name() {
        shows("Struct Point {\n    x\n    y\n}\n/= Point", "Struct Point { x, y }\n\nFields\n  x  any\n  y  any")
            .expect("no field docs");
    }

    #[test]
    fn spit_writes_the_doc_back_above_the_definition() {
        shows("/// Doubles.\nfn d(x) { x * 2 }\n/= d.spit()", "/// Doubles.\nfn d(x) {\n    return x * 2\n}")
            .expect("source text keeps the doc comment");
    }

    #[test]
    fn spit_writes_no_doc_line_for_an_undocumented_definition() {
        shows("fn d(x) { x * 2 }\n/= d.spit()", "fn d(x) {\n    return x * 2\n}")
            .expect("nothing to write back");
    }
}

mod a_term_that_is_not_a_value_shows_its_doc {
    use super::*;

    #[test]
    fn an_operator_on_its_own() {
        shows("/= -", "Difference operator. Subtracts b from a: `a - b`").expect("`-` alone names the operator");
    }

    #[test]
    fn an_operator_in_an_expression_is_still_arithmetic() {
        shows("/= 5 - 2", "3").expect("only the bare operator is documented");
    }

    #[test]
    fn a_keyword_on_its_own() {
        shows("/= Struct", "Struct declaration. Names a record type and its fields: `Struct Point { x, y: int }`")
            .expect("keywords cannot be evaluated, so their doc is shown");
    }

    #[test]
    fn the_inline_doc_delimiter_explains_itself() {
        shows(
            "/= \\\\",
            "Inline doc. Documents the parameter, field or binding it follows, closed on the same line: `fn f(n \\\\ count \\\\)`",
        )
        .expect("a lone `\\\\` cannot lex, so its doc is shown");
    }

    #[test]
    fn the_inner_doc_marker_explains_itself() {
        shows("/= //!", "Inner doc comment. Documents the module it opens, in Markdown: `//! Geometry helpers.`")
            .expect("`//!` alone is a comment, so its doc is shown");
    }

    #[test]
    fn an_undocumented_name_still_fails() {
        fails("/= nosuch", "undefined variable 'nosuch'").expect("no doc, so the error stands");
    }

    #[test]
    fn a_builtin_function_value_shows_its_doc() {
        shows("/= sqrt", "Square root: `sqrt(x)`").expect("a builtin evaluates to a function, shown by its doc");
    }

    #[test]
    fn a_variable_shadows_the_doc_of_its_name() {
        shows("let int = 4\n/= int", "4").expect("a value always wins over documentation");
    }
}

struct VoltHook;

impl InterpreterHook for VoltHook {
    fn name(&self) -> &str {
        "volts"
    }

    fn doc(&self, term: &str) -> Option<String> {
        match term {
            "sum" => Some("Adds volts as well.".to_string()),
            "coil" => Some("A wound conductor: `coil: Coil {}`".to_string()),
            _ => None,
        }
    }
}

mod a_hook_extends_the_documentation {
    use super::*;

    fn with_hook(src: &str) -> Result<String, String> {
        let mut interp = Interpreter::new();
        interp.register_hook(Rc::new(VoltHook)).expect("one hook registers");
        last_line(evaluate_document_with_interp(&mut interp, src))
    }

    #[test]
    fn its_text_follows_cordials_for_a_builtin() {
        assert_eq!(
            with_hook("/= sum"),
            Ok("Sum of the numbers in an array, nested arrays included: `sum(xs)`\n\nAdds volts as well.".to_string()),
        );
    }

    #[test]
    fn its_own_term_shows_its_text_alone() {
        assert_eq!(with_hook("/= coil"), Ok("A wound conductor: `coil: Coil {}`".to_string()));
    }

    #[test]
    fn without_the_hook_the_term_is_unknown() {
        fails("/= coil", "undefined variable 'coil'").expect("the term belongs to the hook");
    }
}

mod every_builtin_is_documented {
    use crate::interp::builtins::NAMES;
    use crate::interp::docs::builtin_doc;

    #[test]
    fn each_listed_name_has_a_doc() {
        let missing: Vec<&str> = NAMES.iter().copied().filter(|n| builtin_doc(n).is_none()).collect();
        assert_eq!(missing, Vec::<&str>::new());
    }

    #[test]
    fn an_unlisted_name_has_none() {
        assert_eq!(builtin_doc("definitely_not_a_builtin"), None);
    }
}

mod a_doc_edit_leaves_the_compiled_definition_alone {
    use crate::interp::{definition_hash, parse_program};

    fn hash(src: &str) -> u64 {
        definition_hash(&parse_program(src).expect("the definition parses")[0])
    }

    #[test]
    fn the_fingerprint_ignores_the_doc() {
        assert_eq!(hash("/// Doubles.\nfn d(x) { x * 2 }"), hash("fn d(x) { x * 2 }"));
    }

    #[test]
    fn the_fingerprint_follows_the_body() {
        assert_ne!(hash("fn d(x) { x * 2 }"), hash("fn d(x) { x * 3 }"));
    }

    #[test]
    fn the_fingerprint_ignores_inline_docs() {
        assert_eq!(
            hash("fn d(x \\\\ input \\\\) {\n    let y = x * 2 \\\\ doubled \\\\\n    y\n}"),
            hash("fn d(x) {\n    let y = x * 2\n    y\n}"),
        );
    }
}

mod an_inline_doc_documents_what_it_follows {
    use super::*;

    #[test]
    fn a_parameter_doc_describes_it_under_arguments() {
        shows(
            "fn etc(n \\\\ position for etc to reach \\\\, i \\\\ starting value \\\\) {\n    n + i\n}\n/= etc",
            "fn etc(n, i) -> value\n\nArguments\n  n  any  position for etc to reach\n  i  any  starting value\n\nReturns\n  any",
        )
        .expect("the signature stays clean and each argument reads its doc");
    }

    #[test]
    fn a_parameter_doc_sits_beside_its_type() {
        shows(
            "fn f(n: int \\\\ count \\\\) {\n    n\n}\n/= f",
            "fn f(n: int) -> value\n\nArguments\n  n  int  count\n\nReturns\n  n  any",
        )
        .expect("the type stays in the signature, and the row shows it beside the doc");
    }

    #[test]
    fn the_shorthand_takes_parameter_docs_too() {
        shows("sq(x \\\\ side \\\\) = x * x\n/= sq", "fn sq(x) -> value\n\nArguments\n  x  any  side\n\nReturns\n  any")
            .expect("`name(x) = ...` reads inline docs");
    }

    #[test]
    fn a_page_reads_like_a_manual() {
        shows(
            concat!(
                "pub fn myFun(rounds \\\\ how many iterations to run the loop for \\\\, ",
                "base \\\\ what number to use as the base multiplier \\\\) {\n",
                "    let value = base \\\\ final value \\\\\n",
                "    for i in 0..rounds {\n",
                "        value = value / rounds * base\n",
                "    }\n",
                "    value\n",
                "}\n",
                "/= myFun",
            ),
            concat!(
                "pub fn myFun(rounds, base) -> value\n\nArguments\n",
                "  rounds  any  how many iterations to run the loop for\n",
                "  base    any  what number to use as the base multiplier\n",
                "\nReturns\n",
                "  value  any  final value",
            ),
        )
        .expect("names, types and descriptions line up, and the local the body hands back describes the return");
    }

    #[test]
    fn an_unclosed_doc_is_an_error() {
        fails("fn f(n \\\\ open) {\n    n\n}", "unclosed `\\\\` doc: close it with `\\\\` on the same line")
            .expect("the closing delimiter is required");
    }

    #[test]
    fn a_local_doc_stays_out_of_the_signature() {
        shows(
            "fn etc(n) {\n    let pos = n * 2 \\\\ doubled \\\\\n    pos\n}\n/= etc",
            "fn etc(n) -> value\n\nArguments\n  n  any\n\nReturns\n  pos  any  doubled",
        )
        .expect("a local lives only inside the call, so its doc reaches the page through what the body hands back");
    }

    #[test]
    fn a_local_doc_travels_with_the_source() {
        shows(
            "fn etc(n) {\n    let pos = n * 2 \\\\ doubled \\\\\n    pos\n}\n/= etc.spit()",
            "fn etc(n) {\n    let pos = n * 2 \\\\ doubled \\\\\n    pos\n}",
        )
        .expect("spit writes the local doc back beside its binding");
    }

    #[test]
    fn a_return_doc_travels_with_the_source() {
        shows(
            "fn f(n) {\n    let v = n * 2 \\\\ doubled \\\\\n    v \\\\ the answer \\\\\n}\n/= f.spit()",
            "fn f(n) {\n    let v = n * 2 \\\\ doubled \\\\\n    v \\\\ the answer \\\\\n}",
        )
        .expect("spit writes the return doc after the value handed back, and the local's beside its binding");
    }

    #[test]
    fn a_doc_inside_an_expression_changes_nothing() {
        shows("let x = 1 + \\\\ note \\\\ 2\n/= x", "3").expect("a doc between tokens is not code");
    }

    #[test]
    fn a_doc_beside_a_top_level_binding_leaves_its_value() {
        shows("let x = 5 \\\\ five \\\\\n/= x", "5").expect("the value is what `/=` shows");
    }
}

fn section(src: &str, heading: &str) -> Result<Option<Vec<String>>, String> {
    let page = last_line(evaluate_document(src))?;
    let mut lines = page.lines().skip_while(|l| *l != heading);
    Ok(lines.next().map(|_| lines.take_while(|l| !l.is_empty()).map(|l| l.trim().to_string()).collect()))
}

fn rows(found: &[&str]) -> Result<Option<Vec<String>>, String> {
    Ok(Some(found.iter().map(|r| r.to_string()).collect()))
}

mod the_return_is_described {
    use super::*;

    #[test]
    fn by_a_doc_after_the_last_expression() {
        assert_eq!(
            section("fn tail(n) {\n    n * 3 \\\\ three times n \\\\\n}\n/= tail", "Returns"),
            rows(&["any  three times n"]),
        );
    }

    #[test]
    fn not_by_a_doc_on_a_local_the_body_does_not_hand_back() {
        let src = "fn tail(n) {\n    let t = n * 3 \\\\ three times n \\\\\n    t + 1\n}\n/= tail";
        assert_eq!(
            (section(src, "Returns"), section(src, "Locals")),
            (rows(&["any"]), rows(&["t  any  three times n"])),
        );
    }

    #[test]
    fn by_a_doc_after_return() {
        assert_eq!(
            section("fn twice(n) {\n    return n * 2 \\\\ twice n \\\\\n}\n/= twice", "Returns"),
            rows(&["any  twice n"]),
        );
    }

    #[test]
    fn not_by_a_doc_after_any_other_statement() {
        assert_eq!(
            section("fn twice(n) {\n    n + 1 \\\\ noted \\\\\n    return n * 2\n}\n/= twice", "Returns"),
            rows(&["any"]),
        );
    }

    #[test]
    fn by_the_doc_of_the_local_it_hands_back() {
        let src = "fn f(n) {\n    let v = n * 2 \\\\ doubled \\\\\n    v\n}\n/= f";
        assert_eq!(
            (section(src, "Returns"), section(src, "Locals")),
            (rows(&["v  any  doubled"]), Ok(None)),
        );
    }

    #[test]
    fn by_its_own_doc_when_it_has_one_and_the_local_keeps_its_own() {
        let src = "fn f(n) {\n    let v = n * 2 \\\\ doubled \\\\\n    v \\\\ the answer \\\\\n}\n/= f";
        assert_eq!(
            (section(src, "Returns"), section(src, "Locals")),
            (rows(&["v  any  the answer"]), rows(&["v  any  doubled"])),
        );
    }
}

mod documented_locals_are_listed {
    use super::*;

    #[test]
    fn with_their_declared_types_and_docs() {
        let src = "fn split(n) {\n    let half = n / 2 \\\\ half of n \\\\\n    let whole: int = n \\\\ n as given \\\\\n    half + whole\n}\n/= split";
        assert_eq!(
            section(src, "Locals"),
            rows(&["half   any  half of n", "whole  int  n as given"]),
        );
    }

    #[test]
    fn and_an_undocumented_one_is_left_out() {
        assert_eq!(section("fn split(n) {\n    let half = n / 2\n    half + 1\n}\n/= split", "Locals"), Ok(None));
    }
}

mod a_function_defined_inside_another {
    use super::*;

    #[test]
    fn is_listed_on_the_outer_page() {
        let src = "fn outer(x) {\n    /// Squares its input.\n    fn inner(y) {\n        y * y\n    }\n    inner(x)\n}\n/= outer";
        assert_eq!(section(src, "Functions"), rows(&["fn inner(y) -> value  Squares its input."]));
    }

    #[test]
    fn but_one_defined_beside_it_is_not() {
        let src = "/// Squares its input.\nfn inner(y) {\n    y * y\n}\nfn outer(x) {\n    inner(x)\n}\n/= outer";
        assert_eq!(section(src, "Functions"), Ok(None));
    }
}

mod a_trait_and_its_implementations {
    use super::*;

    const SHAPES: &str = concat!(
        "/// A shape with an area.\ntrait Shape {\n    /// Area enclosed.\n    fn area(self)\n}\n",
        "Struct Sq { side }\nStruct Circ { r }\n",
        "impl Shape for Sq {\n    fn area(self) {\n        self.side * self.side\n    }\n}\n",
        "impl Shape for Circ {\n    /// Pi r squared.\n    fn area(self) {\n        3.14159 * self.r * self.r\n    }\n}\n",
    );

    fn inherent(source: &str) -> String {
        source.replace("impl Shape for Sq", "impl Sq")
    }

    #[test]
    fn the_trait_page_lists_the_types_implementing_it() {
        assert_eq!(section(&format!("{SHAPES}/= Shape"), "Implemented by"), rows(&["Sq", "Circ"]));
    }

    #[test]
    fn an_inherent_impl_is_not_listed() {
        assert_eq!(section(&format!("{}/= Shape", inherent(SHAPES)), "Implemented by"), rows(&["Circ"]));
    }

    #[test]
    fn an_undocumented_method_takes_the_doc_the_trait_gave_it() {
        shows(
            &format!("{SHAPES}/= Sq::area"),
            "fn area(self) -> value\n\nArea enclosed.\n\nArguments\n  self  Sq\n\nReturns\n  any",
        )
        .expect("the trait documents area, and Sq's area says nothing of its own");
    }

    #[test]
    fn a_method_outside_the_trait_impl_takes_nothing() {
        shows(
            &format!("{}/= Sq::area", inherent(SHAPES)),
            "fn area(self) -> value\n\nArguments\n  self  Sq\n\nReturns\n  any",
        )
        .expect("an inherent impl owes the trait nothing, so it inherits nothing");
    }

    #[test]
    fn a_documented_method_keeps_its_own_doc() {
        shows(
            &format!("{SHAPES}/= Circ::area"),
            "fn area(self) -> value\n\nPi r squared.\n\nArguments\n  self  Circ\n\nReturns\n  any",
        )
        .expect("the trait's doc fills only a method that has none");
    }

    #[test]
    fn a_name_that_is_only_methods_lists_every_implementation() {
        shows(
            &format!("{SHAPES}/= area"),
            "fn area\n\nImplemented by\n  Circ  fn area(self) -> value  Pi r squared.\n  Sq    fn area(self) -> value  Area enclosed.",
        )
        .expect("area names no function, so each type's area is listed");
    }

    #[test]
    fn a_function_of_that_name_shows_its_own_page() {
        shows(
            &format!("{SHAPES}fn area(w, h) {{ w * h }}\n/= area"),
            "fn area(w, h) -> value\n\nArguments\n  w  any\n  h  any\n\nReturns\n  any",
        )
        .expect("a call to area reaches the function, so its page is the one shown");
    }

    #[test]
    fn a_builtin_of_that_name_keeps_its_doc() {
        shows("Struct Sq { side }\nimpl Sq {\n    fn len(self) {\n        self.side\n    }\n}\n/= len", "Number of elements, or characters in a string: `len(xs)`")
            .expect("a call to len reaches the builtin, so its doc is the one shown");
    }
}

mod a_module_documents_itself {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    const AREA_PAGE: &str = concat!(
        "fn area(w, h) -> value\n\nArea of a rectangle.\n\n",
        "Arguments\n  w  any\n  h  any\n\nReturns\n  any",
    );

    fn module(tag: &str, source: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("acord-docs-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("the temp dir is writable");
        let file = dir.join("geometry.cord");
        fs::write(&file, source).expect("the module file is writable");
        file
    }

    fn shown_after_use(tag: &str, source: &str, doc: &str) -> Result<String, String> {
        let file = module(tag, source);
        let mut interp = Interpreter::new();
        interp.add_module_path("geometry", &file);
        let shown = last_line(evaluate_document_with_interp(&mut interp, doc));
        let _ = fs::remove_dir_all(file.parent().expect("the module sits in its dir"));
        shown
    }

    #[test]
    fn its_name_shows_the_whole_module_as_markdown() {
        assert_eq!(
            shown_after_use("inner", "//! Geometry helpers.\n//! Points and areas.\nfn area(w, h) { w * h }", "use geometry\n/= geometry"),
            Ok("# geometry\n\nGeometry helpers.\nPoints and areas.\n\n## Functions\n\n### area\n\n```cordial\nfn area(w, h) -> value\n```\n\n**Arguments**\n\n- `w` any\n- `h` any\n\n**Returns**\n\n- any\n".to_string()),
        );
    }

    #[test]
    fn a_module_without_an_inner_doc_still_lists_its_items() {
        assert_eq!(
            shown_after_use("bare", "fn area(w, h) { w * h }", "use geometry\n/= geometry"),
            Ok("# geometry\n\n## Functions\n\n### area\n\n```cordial\nfn area(w, h) -> value\n```\n\n**Arguments**\n\n- `w` any\n- `h` any\n\n**Returns**\n\n- any\n".to_string()),
        );
    }

    #[test]
    fn a_module_that_was_never_used_is_unknown() {
        assert_eq!(
            shown_after_use("unused", "fn area(w, h) { w * h }", "/= geometry"),
            Err("undefined variable 'geometry'".to_string()),
        );
    }

    #[test]
    fn the_table_sigil_lists_its_items_as_rows() {
        assert_eq!(
            shown_after_use("table", "/// Area of a rectangle.\nfn area(w, h) { w * h }", "use geometry\n/=| geometry"),
            Ok(r#"[["kind","name","signature","doc"],["function","area","fn area(w, h) -> value","Area of a rectangle."]]"#.to_string()),
        );
    }

    #[test]
    fn the_tree_sigil_keys_its_items_by_name() {
        let file = module("tree", "/// Area of a rectangle.\nfn area(w, h) { w * h }\nStruct Point { x }");
        let mut interp = Interpreter::new();
        interp.add_module_path("geometry", &file);
        interp.exec("use geometry").expect("the module loads");
        let tree = interp.doc_value("geometry", &crate::interp::EvalFormat::Tree).map(|v| v.display());
        let _ = fs::remove_dir_all(file.parent().expect("the module sits in its dir"));
        assert_eq!(
            tree,
            Some("{Point: {kind: \"struct\", signature: \"Struct Point { x }\"}, area: {doc: \"Area of a rectangle.\", kind: \"function\", signature: \"fn area(w, h) -> value\"}}".to_string()),
        );
    }

    #[test]
    fn a_variable_named_like_a_module_shows_its_value() {
        assert_eq!(
            shown_after_use("shadow", "fn area(w, h) { w * h }", "use geometry\nlet geometry = 3\n/= geometry"),
            Ok("3".to_string()),
        );
    }

    #[test]
    fn an_imported_function_keeps_its_doc() {
        assert_eq!(
            shown_after_use("import", "/// Area of a rectangle.\nfn area(w, h) { w * h }", "use geometry\n/= area"),
            Ok(AREA_PAGE.to_string()),
        );
    }

    #[test]
    fn a_single_imported_item_keeps_its_doc() {
        assert_eq!(
            shown_after_use("item", "/// Area of a rectangle.\nfn area(w, h) { w * h }\nfn perimeter(w, h) { 2 * (w + h) }", "use geometry::area\n/= area"),
            Ok(AREA_PAGE.to_string()),
        );
    }

    const SHAPE_MODULE: &str = concat!(
        "trait Shape {\n    fn area(self)\n}\nStruct Sq { side }\n",
        "impl Shape for Sq {\n    fn area(self) {\n        self.side\n    }\n}",
    );

    #[test]
    fn an_imported_trait_keeps_the_types_implementing_it() {
        assert_eq!(
            shown_after_use("impls", SHAPE_MODULE, "use geometry\n/= Shape"),
            Ok("trait Shape { fn area }\n\nMethods\n  area\n\nImplemented by\n  Sq".to_string()),
        );
    }

    #[test]
    fn an_imported_trait_whose_module_never_implements_it_lists_none() {
        assert_eq!(
            shown_after_use("no-impls", &SHAPE_MODULE.replace("impl Shape for Sq", "impl Sq"), "use geometry\n/= Shape"),
            Ok("trait Shape { fn area }\n\nMethods\n  area".to_string()),
        );
    }

    #[test]
    fn an_inner_doc_after_code_is_not_the_modules() {
        assert_eq!(crate::interp::inner_doc("fn f(x) { x }\n//! late"), None);
    }
}

mod the_block_forms {
    use super::*;

    #[test]
    fn a_block_doc_documents_the_definition_below_it() {
        assert_eq!(
            last_line(evaluate_document("//* Adds two numbers. *//\nfn add(a, b) {\n    a + b\n}\n/= add")),
            Ok("fn add(a, b) -> value\n\nAdds two numbers.\n\nArguments\n  a  any\n  b  any\n\nReturns\n  any".to_string()),
        );
    }

    #[test]
    fn a_block_doc_spanning_lines_keeps_every_line() {
        assert_eq!(
            last_line(evaluate_document("//* Adds two numbers.\nIt takes any two. *//\nfn add(a, b) {\n    a + b\n}\n/= add")),
            Ok("fn add(a, b) -> value\n\nAdds two numbers.\nIt takes any two.\n\nArguments\n  a  any\n  b  any\n\nReturns\n  any".to_string()),
        );
    }

    #[test]
    fn the_same_words_without_the_markers_are_not_a_doc() {
        assert_eq!(
            last_line(evaluate_document("Adds two numbers.\nfn add(a, b) {\n    a + b\n}\n/= add")),
            Ok("fn add(a, b) -> value\n\nArguments\n  a  any\n  b  any\n\nReturns\n  any".to_string()),
        );
    }

    #[test]
    fn a_closed_block_doc_lexes_and_an_unclosed_one_is_an_error() {
        assert_eq!(
            crate::interp::tokenize("//* Adds two numbers. *//", crate::interp::Lexicon::default())
                .map(|tokens| tokens.into_iter().filter_map(|t| match t.kind {
                    crate::interp::TokenKind::DocComment(text) => Some(text),
                    _ => None,
                }).collect::<Vec<_>>()),
            Ok(vec!["Adds two numbers.".to_string()]),
        );
        assert_eq!(
            crate::interp::tokenize("//* Adds two numbers.", crate::interp::Lexicon::default()).map_err(|e| e.to_string()),
            Err("unclosed `//*` doc: close it with `*//`".to_string()),
        );
    }

    #[test]
    fn a_multiline_inline_doc_documents_the_parameter_it_follows() {
        let source = concat!(r"fn f(n \\\ count", "\n", r"for it \\\", "\n", ") {\n    n\n}\n/= f");
        assert_eq!(section(source, "Arguments"), rows(&["n  any  count for it"]));
    }

    #[test]
    fn a_closed_multiline_inline_doc_lexes_and_an_unclosed_one_is_an_error() {
        let closed = concat!("f(n ", r"\\\ count", "\n", r"for it \\\", "\n", ")");
        assert_eq!(
            crate::interp::lex_source(closed, crate::interp::Lexicon::default())
                .map(|lexed| lexed.inline_docs.into_iter().map(|doc| doc.text).collect::<Vec<_>>()),
            Ok(vec!["count\nfor it".to_string()]),
        );
        assert_eq!(
            crate::interp::tokenize(concat!("fn f(n ", r"\\\ open", ") {\n    n\n}"), crate::interp::Lexicon::default())
                .map_err(|e| e.to_string()),
            Err(concat!("unclosed `", r"\\\", "` doc: close it with `", r"\\\", "`").to_string()),
        );
    }

    #[test]
    fn a_block_comment_changes_nothing() {
        assert_eq!(shows("/* two plus three */\n/= 2 + 3", "5"), Ok(()));
        assert_eq!(shows("/= 2 + 3 /* two plus three */", "5"), Ok(()));
    }

    fn token_kinds(source: &str) -> Result<Vec<crate::interp::TokenKind>, String> {
        crate::interp::tokenize(source, crate::interp::Lexicon::default())
            .map(|tokens| tokens.into_iter().map(|t| t.kind).filter(|k| *k != crate::interp::TokenKind::Eof).collect())
            .map_err(|e| e.to_string())
    }

    #[test]
    fn a_block_comment_leaves_the_token_stream_alone_and_an_unclosed_one_is_an_error() {
        assert_eq!(token_kinds("2 + 3 /* note */"), token_kinds("2 + 3"));
        assert_eq!(
            token_kinds("2 + 3 /* note"),
            Err("unclosed `/*` comment: close it with `*/`".to_string()),
        );
    }

    #[test]
    fn spit_writes_a_multiline_doc_back_in_its_own_form() {
        let source = concat!(r"fn f(n \\\ count", "\n", r"for it \\\", "\n", ") {\n    n\n}\n/= f.spit()");
        let wanted = concat!(r"fn f(n \\\ count", "\n", r"for it \\\) {", "\n", "    return n\n}");
        assert_eq!(shows(source, wanted), Ok(()));
    }
}
