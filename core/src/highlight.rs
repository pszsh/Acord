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

pub fn highlight_source(source: &str, lang_id: &str) -> Vec<HighlightSpan> {
    let def = match lang_def(lang_id) {
        Some(d) => d,
        None => return Vec::new(),
    };

    let config = match make_config(def, lang_id) {
        Some(c) => c,
        None => return Vec::new(),
    };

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
