use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use tree_sitter::Language;
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

const HIGHLIGHT_NAMES: &[&str] = &[
    "keyword",
    "function",
    "function.builtin",
    "type",
    "type.builtin",
    "constructor",
    "constant",
    "constant.builtin",
    "string",
    "number",
    "comment",
    "variable",
    "variable.builtin",
    "variable.parameter",
    "operator",
    "punctuation",
    "punctuation.bracket",
    "punctuation.delimiter",
    "property",
    "tag",
    "attribute",
    "label",
    "escape",
    "embedded",
];

#[derive(serde::Serialize)]
pub struct HighlightSpan {
    pub start: usize,
    pub end: usize,
    pub kind: u8,
}

const SEXP_VALUE_WORDS: &str = r#"
((symbol) @constant.builtin
 (#match? @constant.builtin "^(yes|no|true|false|none|default|inherited|free|locked|hidden|solid|outline|dash|dot|dash_dot|dash_dot_dot|edge|full|rect|rectangle|circle|oval|roundrect|trapezoid|custom|curved|smd|through_hole|thru_hole|np_thru_hole|connect|virtual|board_only|allowed|not_allowed|left|right|top|bottom|center|mirror|signal|power|mixed|jumper|user|thermal_reliefs|thru_hole_only|blind|micro)$"))

(list
  .
  (symbol) @function)
"#;

struct LangDef {
    language: Language,
    highlights: &'static [&'static str],
    injections: &'static str,
    locals: &'static str,
}

fn lang_def(lang_id: &str) -> Option<LangDef> {
    let ld = match lang_id {
        "rust" => LangDef {
            language: tree_sitter_rust::LANGUAGE.into(),
            highlights: &[tree_sitter_rust::HIGHLIGHTS_QUERY],
            injections: tree_sitter_rust::INJECTIONS_QUERY,
            locals: "",
        },
        "c" => LangDef {
            language: tree_sitter_c::LANGUAGE.into(),
            highlights: &[tree_sitter_c::HIGHLIGHT_QUERY],
            injections: "",
            locals: "",
        },
        "cpp" => LangDef {
            language: tree_sitter_cpp::LANGUAGE.into(),
            highlights: &[tree_sitter_cpp::HIGHLIGHT_QUERY, tree_sitter_c::HIGHLIGHT_QUERY],
            injections: "",
            locals: "",
        },
        "javascript" | "jsx" => LangDef {
            language: tree_sitter_javascript::LANGUAGE.into(),
            highlights: &[
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY,
            ],
            injections: tree_sitter_javascript::INJECTIONS_QUERY,
            locals: tree_sitter_javascript::LOCALS_QUERY,
        },
        "typescript" => LangDef {
            language: tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            highlights: &[
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY,
            ],
            injections: "",
            locals: tree_sitter_typescript::LOCALS_QUERY,
        },
        "tsx" => LangDef {
            language: tree_sitter_typescript::LANGUAGE_TSX.into(),
            highlights: &[
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY,
            ],
            injections: "",
            locals: tree_sitter_typescript::LOCALS_QUERY,
        },
        "python" => LangDef {
            language: tree_sitter_python::LANGUAGE.into(),
            highlights: &[tree_sitter_python::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
        "go" => LangDef {
            language: tree_sitter_go::LANGUAGE.into(),
            highlights: &[tree_sitter_go::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
        "ruby" => LangDef {
            language: tree_sitter_ruby::LANGUAGE.into(),
            highlights: &[tree_sitter_ruby::HIGHLIGHTS_QUERY],
            injections: "",
            locals: tree_sitter_ruby::LOCALS_QUERY,
        },
        "bash" | "shell" => LangDef {
            language: tree_sitter_bash::LANGUAGE.into(),
            highlights: &[tree_sitter_bash::HIGHLIGHT_QUERY],
            injections: "",
            locals: "",
        },
        "java" => LangDef {
            language: tree_sitter_java::LANGUAGE.into(),
            highlights: &[tree_sitter_java::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
        "html" => LangDef {
            language: tree_sitter_html::LANGUAGE.into(),
            highlights: &[tree_sitter_html::HIGHLIGHTS_QUERY],
            injections: tree_sitter_html::INJECTIONS_QUERY,
            locals: "",
        },
        "css" | "scss" | "less" => LangDef {
            language: tree_sitter_css::LANGUAGE.into(),
            highlights: &[tree_sitter_css::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
        "json" => LangDef {
            language: tree_sitter_json::LANGUAGE.into(),
            highlights: &[tree_sitter_json::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
        "lua" => LangDef {
            language: tree_sitter_lua::LANGUAGE.into(),
            highlights: &[tree_sitter_lua::HIGHLIGHTS_QUERY],
            injections: tree_sitter_lua::INJECTIONS_QUERY,
            locals: tree_sitter_lua::LOCALS_QUERY,
        },
        "php" => LangDef {
            language: tree_sitter_php::LANGUAGE_PHP.into(),
            highlights: &[tree_sitter_php::HIGHLIGHTS_QUERY],
            injections: tree_sitter_php::INJECTIONS_QUERY,
            locals: "",
        },
        "toml" => LangDef {
            language: tree_sitter_toml_ng::LANGUAGE.into(),
            highlights: &[tree_sitter_toml_ng::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
        "yaml" => LangDef {
            language: tree_sitter_yaml::LANGUAGE.into(),
            highlights: &[tree_sitter_yaml::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
        "swift" => LangDef {
            language: tree_sitter_swift::LANGUAGE.into(),
            highlights: &[tree_sitter_swift::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
        "zig" => LangDef {
            language: tree_sitter_zig::LANGUAGE.into(),
            highlights: &[tree_sitter_zig::HIGHLIGHTS_QUERY],
            injections: tree_sitter_zig::INJECTIONS_QUERY,
            locals: "",
        },
        "sql" => LangDef {
            language: tree_sitter_sequel::LANGUAGE.into(),
            highlights: &[tree_sitter_sequel::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
        "sexp" | "kicad" | "scheme" => LangDef {
            language: tree_sitter_scheme::LANGUAGE.into(),
            highlights: &[tree_sitter_scheme::HIGHLIGHTS_QUERY, SEXP_VALUE_WORDS],
            injections: "",
            locals: "",
        },
        "make" | "makefile" => LangDef {
            language: tree_sitter_make::LANGUAGE.into(),
            highlights: &[tree_sitter_make::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
        _ => return None,
    };
    Some(ld)
}

fn make_config(def: LangDef, name: &str) -> Option<HighlightConfiguration> {
    let highlights = def.highlights.join("\n");
    let mut config = HighlightConfiguration::new(
        def.language,
        name,
        &highlights,
        def.injections,
        def.locals,
    ).ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

type Compiled = Option<Arc<HighlightConfiguration>>;

static COMPILED: LazyLock<Mutex<HashMap<String, Compiled>>> = LazyLock::new(Default::default);

fn config(lang_id: &str) -> Compiled {
    let def = lang_def(lang_id)?;
    let mut compiled = COMPILED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = compiled.get(lang_id) {
        return found.clone();
    }
    let made = make_config(def, lang_id).map(Arc::new);
    compiled.insert(lang_id.to_string(), made.clone());
    made
}

pub fn highlight_source(source: &str, lang_id: &str) -> Vec<HighlightSpan> {
    let Some(config) = config(lang_id) else { return Vec::new() };

    let mut highlighter = Highlighter::new();
    let events = match highlighter.highlight(&config, source.as_bytes(), None, |_| None) {
        Ok(e) => e,
        Err(_) => return Vec::new(),
    };

    let mut spans = Vec::new();
    let mut stack: Vec<u8> = Vec::new();

    for event in events {
        match event {
            Ok(HighlightEvent::Source { start, end }) => {
                if let Some(&kind) = stack.last() {
                    spans.push(HighlightSpan { start, end, kind });
                }
            }
            Ok(HighlightEvent::HighlightStart(h)) => {
                stack.push(h.0 as u8);
            }
            Ok(HighlightEvent::HighlightEnd) => {
                stack.pop();
            }
            Err(_) => break,
        }
    }

    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLES: &[(&str, &str)] = &[
        ("rust", "fn main() {\n    let x = \"hi\";\n}\n"),
        ("c", "int main(void) {\n    return 0;\n}\n"),
        ("cpp", "int main() {\n    return 0;\n}\n"),
        ("javascript", "const x = \"hi\";\n"),
        ("jsx", "const x = \"hi\";\n"),
        ("typescript", "const x: number = 1;\n"),
        ("tsx", "const x: number = 1;\n"),
        ("python", "def f():\n    return \"hi\"\n"),
        ("go", "package main\n\nfunc main() {}\n"),
        ("ruby", "def f\n  \"hi\"\nend\n"),
        ("bash", "echo \"hi\"\n"),
        ("shell", "echo \"hi\"\n"),
        ("java", "class A {\n    int b = 1;\n}\n"),
        ("html", "<p class=\"a\">hi</p>\n"),
        ("css", "a {\n    color: red;\n}\n"),
        ("scss", "a {\n    color: red;\n}\n"),
        ("less", "a {\n    color: red;\n}\n"),
        ("json", "{\"a\": 1}\n"),
        ("lua", "local x = \"hi\"\n"),
        ("php", "<?php\n$x = \"hi\";\n"),
        ("toml", "[a]\nb = \"hi\"\n"),
        ("yaml", "a: \"hi\"\n"),
        ("swift", "let x = \"hi\"\n"),
        ("zig", "const x = \"hi\";\n"),
        ("sql", "SELECT 1;\n"),
        ("make", "all:\n\techo hi\n"),
        ("makefile", "all:\n\techo hi\n"),
        ("sexp", "(footprint \"x\" (at 0 0))\n"),
        ("kicad", "(footprint \"x\" (at 0 0))\n"),
        ("scheme", "(define x \"hi\")\n"),
    ];

    #[test]
    fn every_supported_language_loads_and_highlights() {
        let mut dead: Vec<&str> = Vec::new();
        for (lang, src) in SAMPLES {
            if highlight_source(src, lang).is_empty() {
                dead.push(lang);
            }
        }
        assert!(dead.is_empty(), "these languages produced no spans: {dead:?}");
    }

    #[test]
    fn a_language_compiles_once_and_every_call_shares_it() {
        let shared = |a: &str, b: &str| match (config(a), config(b)) {
            (Some(first), Some(second)) => Arc::ptr_eq(&first, &second),
            _ => false,
        };
        assert!(shared("rust", "rust"), "the second rust highlight reuses the configuration the first compiled");
        assert!(!shared("rust", "c"), "rust and c are compiled apart, so sharing is told apart from it");
    }

    #[test]
    fn every_supported_language_has_a_definition() {
        for (lang, _) in SAMPLES {
            assert!(lang_def(lang).is_some(), "no definition for {lang}");
        }
    }

    #[test]
    fn spans_stay_inside_the_source_and_name_a_configured_highlight() {
        for (lang, src) in SAMPLES {
            for span in highlight_source(src, lang) {
                assert!(span.start <= span.end, "{lang}: inverted span");
                assert!(span.end <= src.len(), "{lang}: span past the end of the source");
                assert!(
                    (span.kind as usize) < HIGHLIGHT_NAMES.len(),
                    "{lang}: highlight index {} is outside the configured names",
                    span.kind
                );
            }
        }
    }

    fn kind_at(src: &str, lang: &str, needle: &str) -> Option<&'static str> {
        let at = src.find(needle)?;
        highlight_source(src, lang)
            .into_iter()
            .find(|s| s.start == at && s.end == at + needle.len())
            .map(|s| HIGHLIGHT_NAMES[s.kind as usize])
    }

    #[test]
    fn an_inheriting_language_highlights_its_base_language_tokens() {
        let cpp = "int main() {\n    return 0;\n}\n";
        assert_eq!(kind_at(cpp, "cpp", "return"), Some("keyword"), "C++ needs C's keywords");
        assert_eq!(kind_at(cpp, "cpp", "0"), Some("number"), "C++ needs C's numbers");

        let ts = "const x: number = \"hi\";\n";
        assert_eq!(kind_at(ts, "typescript", "const"), Some("keyword"), "TS needs JS's keywords");
        assert_eq!(kind_at(ts, "typescript", "\"hi\""), Some("string"), "TS needs JS's strings");
        assert_eq!(kind_at(ts, "tsx", "const"), Some("keyword"), "TSX needs JS's keywords");
    }

    #[test]
    fn a_cpp_only_rule_still_applies_over_the_inherited_c_query() {
        let src = "auto x = 1;\n";
        assert_eq!(kind_at(src, "cpp", "auto"), Some("type"));
    }

    const KICAD: &str =
        "(footprint \"clip\"\n\t(version 20260206)\n\t(layer \"F.Cu\")\n\t(hide yes)\n\t(type default)\n)\n";

    #[test]
    fn a_kicad_expression_colours_the_head_of_every_list_as_the_thing_it_names() {
        assert_eq!(kind_at(KICAD, "kicad", "footprint"), Some("function"));
        assert_eq!(kind_at(KICAD, "kicad", "version"), Some("function"));

        let trailing = "(a layer)\n";
        assert_eq!(
            kind_at(trailing, "kicad", "layer"),
            Some("variable"),
            "the same word away from the head of its list is a value, not the thing the list names"
        );
    }

    mod from_a_kicad_expression_colours_the_head_of_every_list_as_the_thing_it_names {
        use super::*;

        #[test]
        fn its_strings_numbers_and_value_words_each_get_their_own_colour() {
            assert_eq!(kind_at(KICAD, "kicad", "\"F.Cu\""), Some("string"));
            assert_eq!(kind_at(KICAD, "kicad", "20260206"), Some("number"));
            assert_eq!(kind_at(KICAD, "kicad", "yes"), Some("constant.builtin"));

            assert_eq!(kind_at(KICAD, "kicad", "default"), Some("constant.builtin"));

            let shapes = "(pad \"1\" smd roundrect (layers \"F.Cu\") (clearance 0.2))\n";
            assert_eq!(kind_at(shapes, "kicad", "smd"), Some("constant.builtin"));
            assert_eq!(kind_at(shapes, "kicad", "roundrect"), Some("constant.builtin"));

            assert_eq!(
                kind_at(shapes, "kicad", "\"1\""),
                Some("string"),
                "a quoted value is a string whatever it spells, so only bare words are looked up"
            );
        }

        #[test]
        fn a_word_that_is_both_a_list_head_and_a_value_is_coloured_by_where_it_sits() {
            let head = "(center -5.07 3.94)\n";
            assert_eq!(
                kind_at(head, "kicad", "center"),
                Some("function"),
                "at the head of its list the word names the list, whatever else it can mean"
            );

            let value = "(justify center)\n";
            assert_eq!(
                kind_at(value, "kicad", "center"),
                Some("constant.builtin"),
                "the identical word one place to the right is a value, so position is what decides"
            );
        }

        #[test]
        fn a_negative_decimal_reads_as_one_number_rather_than_an_operator_and_a_number() {
            let src = "(center -5.07 3.94)\n";
            assert_eq!(kind_at(src, "kicad", "-5.07"), Some("number"));

            assert_eq!(
                kind_at(src, "kicad", "-"),
                None,
                "the sign belongs to the number, so nothing is coloured as a lone operator"
            );
        }
    }

    #[test]
    fn an_unknown_language_yields_no_spans() {
        assert!(highlight_source("fn main() {}", "brainfuck").is_empty());
        assert!(highlight_source("fn main() {}", "").is_empty());
    }

    #[test]
    fn an_empty_source_yields_no_spans() {
        assert!(highlight_source("", "rust").is_empty());
    }
}
