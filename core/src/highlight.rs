use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use tree_sitter::{CaptureQuantifier, Language, Node, Query, QueryCursor, StreamingIterator};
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

#[derive(serde::Serialize, Clone, Debug, PartialEq, Eq)]
pub struct HighlightSpan {
    pub start: usize,
    pub end: usize,
    pub kind: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    None,
    Auto,
    Lang(&'static str),
}

impl Choice {
    fn drawn(self, detected: &'static str) -> Option<&'static str> {
        match self {
            Choice::None => None,
            Choice::Auto => Some(detected),
            Choice::Lang(lang) => Some(lang),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub start: usize,
    pub detected: &'static str,
    pub shown: Option<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Highlighted {
    pub spans: Vec<HighlightSpan>,
    pub sections: Vec<Section>,
    pub usage: Vec<(&'static str, usize)>,
}

const SEXP_VALUE_WORDS: &str = r#"
((symbol) @constant.builtin
 (#match? @constant.builtin "^(yes|no|true|false|none|default|inherited|free|locked|hidden|solid|outline|dash|dot|dash_dot|dash_dot_dot|edge|full|rect|rectangle|circle|oval|roundrect|trapezoid|custom|curved|smd|through_hole|thru_hole|np_thru_hole|connect|virtual|board_only|allowed|not_allowed|left|right|top|bottom|center|mirror|signal|power|mixed|jumper|user|thermal_reliefs|thru_hole_only|blind|micro)$"))

(list
  .
  (symbol) @function)
"#;

const OPENSCAD_BUILTINS: &str = r#"
(function_call
  name: (identifier) @function.builtin
  (#any-of? @function.builtin
    "abs" "acos" "asin" "atan" "atan2" "ceil" "chr" "concat" "cos" "cross" "exp" "floor"
    "is_bool" "is_function" "is_list" "is_num" "is_string" "is_undef" "len" "ln" "log"
    "lookup" "max" "min" "norm" "ord" "parent_module" "pow" "rands" "round" "search"
    "sign" "sin" "sqrt" "str" "tan" "version" "version_num"))

(module_call
  name: (identifier) @function.builtin
  (#any-of? @function.builtin "children" "fill" "import" "render" "roof"))

(special_variable (identifier) @variable.builtin)
(boolean) @constant.builtin
(dot_index_expression index: (identifier) @property)
"#;

struct LangDef {
    language: Language,
    highlights: &'static [&'static str],
    injections: &'static str,
    locals: &'static str,
}

struct Grammar {
    name: &'static str,
    aliases: &'static [&'static str],
    def: fn() -> LangDef,
}

const GRAMMARS: &[Grammar] = &[
    Grammar {
        name: "bash",
        aliases: &["sh", "shell", "zsh"],
        def: || LangDef {
            language: tree_sitter_bash::LANGUAGE.into(),
            highlights: &[tree_sitter_bash::HIGHLIGHT_QUERY],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "c",
        aliases: &["h"],
        def: || LangDef {
            language: tree_sitter_c::LANGUAGE.into(),
            highlights: &[tree_sitter_c::HIGHLIGHT_QUERY],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "cpp",
        aliases: &["c++", "cc", "cxx", "hpp", "hxx"],
        def: || LangDef {
            language: tree_sitter_cpp::LANGUAGE.into(),
            highlights: &[tree_sitter_cpp::HIGHLIGHT_QUERY, tree_sitter_c::HIGHLIGHT_QUERY],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "css",
        aliases: &["scss", "less"],
        def: || LangDef {
            language: tree_sitter_css::LANGUAGE.into(),
            highlights: &[tree_sitter_css::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "go",
        aliases: &[],
        def: || LangDef {
            language: tree_sitter_go::LANGUAGE.into(),
            highlights: &[tree_sitter_go::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "html",
        aliases: &["htm"],
        def: || LangDef {
            language: tree_sitter_html::LANGUAGE.into(),
            highlights: &[tree_sitter_html::HIGHLIGHTS_QUERY],
            injections: tree_sitter_html::INJECTIONS_QUERY,
            locals: "",
        },
    },
    Grammar {
        name: "java",
        aliases: &[],
        def: || LangDef {
            language: tree_sitter_java::LANGUAGE.into(),
            highlights: &[tree_sitter_java::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "javascript",
        aliases: &["js", "jsx", "mjs", "cjs"],
        def: || LangDef {
            language: tree_sitter_javascript::LANGUAGE.into(),
            highlights: &[
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY,
            ],
            injections: tree_sitter_javascript::INJECTIONS_QUERY,
            locals: tree_sitter_javascript::LOCALS_QUERY,
        },
    },
    Grammar {
        name: "json",
        aliases: &[],
        def: || LangDef {
            language: tree_sitter_json::LANGUAGE.into(),
            highlights: &[tree_sitter_json::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "lua",
        aliases: &[],
        def: || LangDef {
            language: tree_sitter_lua::LANGUAGE.into(),
            highlights: &[tree_sitter_lua::HIGHLIGHTS_QUERY],
            injections: tree_sitter_lua::INJECTIONS_QUERY,
            locals: tree_sitter_lua::LOCALS_QUERY,
        },
    },
    Grammar {
        name: "make",
        aliases: &["makefile", "mk"],
        def: || LangDef {
            language: tree_sitter_make::LANGUAGE.into(),
            highlights: &[tree_sitter_make::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "openscad",
        aliases: &["scad"],
        def: || LangDef {
            language: tree_sitter_openscad::LANGUAGE.into(),
            highlights: &[tree_sitter_openscad::HIGHLIGHTS_QUERY, OPENSCAD_BUILTINS],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "php",
        aliases: &[],
        def: || LangDef {
            language: tree_sitter_php::LANGUAGE_PHP.into(),
            highlights: &[tree_sitter_php::HIGHLIGHTS_QUERY],
            injections: tree_sitter_php::INJECTIONS_QUERY,
            locals: "",
        },
    },
    Grammar {
        name: "python",
        aliases: &["py"],
        def: || LangDef {
            language: tree_sitter_python::LANGUAGE.into(),
            highlights: &[tree_sitter_python::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "ruby",
        aliases: &["rb"],
        def: || LangDef {
            language: tree_sitter_ruby::LANGUAGE.into(),
            highlights: &[tree_sitter_ruby::HIGHLIGHTS_QUERY],
            injections: "",
            locals: tree_sitter_ruby::LOCALS_QUERY,
        },
    },
    Grammar {
        name: "rust",
        aliases: &["rs"],
        def: || LangDef {
            language: tree_sitter_rust::LANGUAGE.into(),
            highlights: &[tree_sitter_rust::HIGHLIGHTS_QUERY],
            injections: tree_sitter_rust::INJECTIONS_QUERY,
            locals: "",
        },
    },
    Grammar {
        name: "sexp",
        aliases: &[
            "s-expression", "sexpr", "scheme", "scm", "ss", "sls",
            "kicad", "kicad_mod", "kicad_pcb", "kicad_sch", "kicad_sym", "kicad_wks", "kicad_dru",
        ],
        def: || LangDef {
            language: tree_sitter_scheme::LANGUAGE.into(),
            highlights: &[tree_sitter_scheme::HIGHLIGHTS_QUERY, SEXP_VALUE_WORDS],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "sql",
        aliases: &[],
        def: || LangDef {
            language: tree_sitter_sequel::LANGUAGE.into(),
            highlights: &[tree_sitter_sequel::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "swift",
        aliases: &[],
        def: || LangDef {
            language: tree_sitter_swift::LANGUAGE.into(),
            highlights: &[tree_sitter_swift::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "toml",
        aliases: &[],
        def: || LangDef {
            language: tree_sitter_toml_ng::LANGUAGE.into(),
            highlights: &[tree_sitter_toml_ng::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "tsx",
        aliases: &[],
        def: || LangDef {
            language: tree_sitter_typescript::LANGUAGE_TSX.into(),
            highlights: &[
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY,
            ],
            injections: "",
            locals: tree_sitter_typescript::LOCALS_QUERY,
        },
    },
    Grammar {
        name: "typescript",
        aliases: &["ts", "mts", "cts"],
        def: || LangDef {
            language: tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            highlights: &[
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY,
            ],
            injections: "",
            locals: tree_sitter_typescript::LOCALS_QUERY,
        },
    },
    Grammar {
        name: "yaml",
        aliases: &["yml"],
        def: || LangDef {
            language: tree_sitter_yaml::LANGUAGE.into(),
            highlights: &[tree_sitter_yaml::HIGHLIGHTS_QUERY],
            injections: "",
            locals: "",
        },
    },
    Grammar {
        name: "zig",
        aliases: &[],
        def: || LangDef {
            language: tree_sitter_zig::LANGUAGE.into(),
            highlights: &[tree_sitter_zig::HIGHLIGHTS_QUERY],
            injections: tree_sitter_zig::INJECTIONS_QUERY,
            locals: "",
        },
    },
];

fn grammar_named(label: &str) -> Option<&'static Grammar> {
    GRAMMARS.iter().find(|g| g.name == label || g.aliases.contains(&label))
}

pub fn resolve(label: &str) -> Option<&'static str> {
    let label = label.trim().to_ascii_lowercase();
    if label == crate::encoding::BYTES_LANG {
        return Some(crate::encoding::BYTES_LANG);
    }
    if let Some(grammar) = grammar_named(&label) {
        return Some(grammar.name);
    }
    let (_, extension) = label.rsplit_once('.')?;
    resolve(extension)
}

pub fn names() -> impl Iterator<Item = &'static str> {
    GRAMMARS.iter().map(|g| g.name)
}

struct Compiled {
    highlights: HighlightConfiguration,
    injections: Option<Query>,
}

fn embeddings(grammar: &Grammar, def: &LangDef) -> Option<Query> {
    if def.injections.is_empty() {
        return None;
    }
    let mut query = Query::new(&def.language, def.injections).expect("a bundled injection query compiles against its own grammar");
    let content = query.capture_index_for_name("injection.content");
    let mut kept = 0;
    for pattern in 0..query.pattern_count() {
        let names_content = content.is_some_and(|c| query.capture_quantifiers(pattern)[c as usize] != CaptureQuantifier::Zero);
        let embeds_another = query.property_settings(pattern).iter().all(|property| match property.key.as_ref() {
            "injection.self" => false,
            "injection.language" => property.value.as_deref().and_then(resolve).is_some_and(|lang| lang != grammar.name),
            _ => true,
        });
        match names_content && embeds_another {
            true => kept += 1,
            false => query.disable_pattern(pattern),
        }
    }
    (kept > 0).then_some(query)
}

fn compile(grammar: &Grammar) -> Option<Compiled> {
    let def = (grammar.def)();
    let injections = embeddings(grammar, &def);
    let mut highlights = HighlightConfiguration::new(
        def.language,
        grammar.name,
        &def.highlights.join("\n"),
        "",
        def.locals,
    )
    .ok()?;
    highlights.configure(HIGHLIGHT_NAMES);
    Some(Compiled { highlights, injections })
}

type Loaded = Option<Arc<Compiled>>;

static COMPILED: LazyLock<Mutex<HashMap<&'static str, Loaded>>> = LazyLock::new(Default::default);

fn config(lang: &str) -> Option<Arc<Compiled>> {
    let grammar = grammar_named(resolve(lang)?)?;
    let mut compiled = COMPILED.lock().unwrap_or_else(PoisonError::into_inner);
    compiled
        .entry(grammar.name)
        .or_insert_with(|| compile(grammar).map(Arc::new))
        .clone()
}

pub fn highlight_source(source: &str, lang_id: &str) -> Vec<HighlightSpan> {
    highlight(source, lang_id, &|_| Choice::Auto).spans
}

pub fn highlight(source: &str, lang: &str, pick: &dyn Fn(usize) -> Choice) -> Highlighted {
    let mut found = Highlighted::default();
    let Some(name) = resolve(lang) else { return found };
    if name == crate::encoding::BYTES_LANG {
        found.spans = number_runs(source);
        return found;
    }
    let mut layers = Layers { highlighter: Highlighter::new(), pick, found: &mut found };
    let spans = layers.layer(source, 0, source.len(), name, None);
    found.spans = spans;
    found.sections.sort_by_key(|s| s.start);
    found
}

fn kind_named(name: &str) -> u8 {
    HIGHLIGHT_NAMES.iter().position(|n| *n == name).expect("a highlight name Acord draws") as u8
}

pub fn number_runs(source: &str) -> Vec<HighlightSpan> {
    let (open, close) = (crate::encoding::OPEN, crate::encoding::CLOSE);
    let bracket = kind_named("punctuation.bracket");
    let number = kind_named("number");
    let mut spans = Vec::new();
    let mut from = None;
    for (at, ch) in source.char_indices() {
        match (ch, from) {
            (c, None) if c == open => {
                spans.push(HighlightSpan { start: at, end: at + c.len_utf8(), kind: bracket });
                from = Some(at + c.len_utf8());
            }
            (c, Some(start)) if c == close => {
                spans.push(HighlightSpan { start, end: at, kind: number });
                spans.push(HighlightSpan { start: at, end: at + c.len_utf8(), kind: bracket });
                from = None;
            }
            _ => {}
        }
    }
    if let Some(start) = from {
        spans.push(HighlightSpan { start, end: source.len(), kind: number });
    }
    spans
}

struct Injection {
    lang: &'static str,
    ranges: Vec<Range<usize>>,
}

struct Layers<'a> {
    highlighter: Highlighter,
    pick: &'a dyn Fn(usize) -> Choice,
    found: &'a mut Highlighted,
}

impl Layers<'_> {
    fn layer(
        &mut self,
        text: &str,
        offset: usize,
        own_bytes: usize,
        lang: &'static str,
        parent: Option<&'static str>,
    ) -> Vec<HighlightSpan> {
        let Some(compiled) = config(lang) else { return Vec::new() };
        let mut spans: Vec<HighlightSpan> = self.host_spans(&compiled, text, offset);
        let mut lent = 0;
        for injection in self.injections(&compiled, text, lang, parent) {
            let extent = injection.ranges[0].start..injection.ranges[injection.ranges.len() - 1].end;
            let start = offset + extent.start;
            let shown = (self.pick)(start).drawn(injection.lang);
            self.found.sections.push(Section { start, detected: injection.lang, shown });
            let Some(shown) = shown else { continue };
            let inner_bytes: usize = injection.ranges.iter().map(|r| r.len()).sum();
            lent += inner_bytes;
            let inner = self.layer(&masked(text, &injection.ranges, &extent), start, inner_bytes, shown, Some(lang));
            let within: Vec<Range<usize>> = injection.ranges.iter().map(|r| offset + r.start..offset + r.end).collect();
            spans = overlay(spans, clipped(inner, &within));
        }
        add_usage(&mut self.found.usage, lang, own_bytes.saturating_sub(lent));
        spans
    }

    fn host_spans(&mut self, compiled: &Compiled, text: &str, offset: usize) -> Vec<HighlightSpan> {
        let Ok(events) = self.highlighter.highlight(&compiled.highlights, text.as_bytes(), None, |_| None) else {
            return Vec::new();
        };
        let mut spans = Vec::new();
        let mut stack: Vec<u8> = Vec::new();
        for event in events {
            match event {
                Ok(HighlightEvent::Source { start, end }) => {
                    if let Some(&kind) = stack.last()
                        && start < end
                    {
                        spans.push(HighlightSpan { start: offset + start, end: offset + end, kind });
                    }
                }
                Ok(HighlightEvent::HighlightStart(h)) => stack.push(h.0 as u8),
                Ok(HighlightEvent::HighlightEnd) => {
                    stack.pop();
                }
                Err(_) => break,
            }
        }
        spans
    }

    fn injections(
        &mut self,
        compiled: &Compiled,
        text: &str,
        lang: &'static str,
        parent: Option<&'static str>,
    ) -> Vec<Injection> {
        let Some(query) = compiled.injections.as_ref() else { return Vec::new() };
        let parser = &mut self.highlighter.parser;
        parser.set_language(&compiled.highlights.language).expect("a grammar's own language loads into its parser");
        let Some(tree) = parser.parse(text, None) else { return Vec::new() };
        let content_capture = query.capture_index_for_name("injection.content");
        let language_capture = query.capture_index_for_name("injection.language");

        let mut found: Vec<Injection> = Vec::new();
        let mut combined: HashMap<(usize, usize), usize> = HashMap::new();
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(query, tree.root_node(), text.as_bytes());
        while let Some(m) = matches.next() {
            let mut name: Option<&str> = None;
            let mut content: Option<Node> = None;
            for capture in m.captures {
                if Some(capture.index) == language_capture {
                    name = capture.node.utf8_text(text.as_bytes()).ok();
                } else if Some(capture.index) == content_capture {
                    content = Some(capture.node);
                }
            }
            let mut include_children = false;
            let mut joins = false;
            for property in query.property_settings(m.pattern_index) {
                match property.key.as_ref() {
                    "injection.language" if name.is_none() => name = property.value.as_deref(),
                    "injection.parent" if name.is_none() => name = parent,
                    "injection.include-children" => include_children = true,
                    "injection.combined" => joins = true,
                    _ => {}
                }
            }
            let (Some(injected), Some(node)) = (name.and_then(resolve).filter(|&found| found != lang), content) else { continue };
            let ranges = own_ranges(node, include_children);
            if ranges.is_empty() {
                continue;
            }
            let group = node.parent().map(|p| (m.pattern_index, p.id()));
            match group.filter(|_| joins).and_then(|key| combined.get(&key)) {
                Some(&at) => found[at].ranges.extend(ranges),
                None => {
                    if let Some(key) = group.filter(|_| joins) {
                        combined.insert(key, found.len());
                    }
                    found.push(Injection { lang: injected, ranges });
                }
            }
        }

        let mut taken: Vec<Range<usize>> = Vec::new();
        found
            .into_iter()
            .filter(|injection| {
                let strictly_inside = injection.ranges[0].start > 0 || injection.ranges[injection.ranges.len() - 1].end < text.len();
                let free = injection.ranges.iter().all(|r| !overlaps(&taken, r));
                if strictly_inside && free {
                    for r in &injection.ranges {
                        let at = taken.partition_point(|t| t.start < r.start);
                        taken.insert(at, r.clone());
                    }
                }
                strictly_inside && free
            })
            .collect()
    }
}

fn own_ranges(node: Node, include_children: bool) -> Vec<Range<usize>> {
    if include_children {
        return vec![node.byte_range()];
    }
    let mut ranges = Vec::new();
    let mut from = node.start_byte();
    let mut walk = node.walk();
    for child in node.children(&mut walk) {
        if child.start_byte() > from {
            ranges.push(from..child.start_byte());
        }
        from = from.max(child.end_byte());
    }
    if node.end_byte() > from {
        ranges.push(from..node.end_byte());
    }
    ranges
}

fn overlaps(taken: &[Range<usize>], r: &Range<usize>) -> bool {
    let before = taken.partition_point(|t| t.start < r.end);
    before > 0 && taken[before - 1].end > r.start
}

fn masked(text: &str, ranges: &[Range<usize>], extent: &Range<usize>) -> String {
    let mut out = String::with_capacity(extent.len());
    for (at, ch) in text[extent.clone()].char_indices() {
        let byte = extent.start + at;
        if ch == '\n' || ranges.iter().any(|r| r.contains(&byte)) {
            out.push(ch);
        } else {
            out.extend(std::iter::repeat_n(' ', ch.len_utf8()));
        }
    }
    out
}

fn clipped(spans: Vec<HighlightSpan>, within: &[Range<usize>]) -> Vec<HighlightSpan> {
    spans
        .into_iter()
        .flat_map(|span| {
            within.iter().filter_map(move |r| {
                let start = span.start.max(r.start);
                let end = span.end.min(r.end);
                (start < end).then_some(HighlightSpan { start, end, kind: span.kind })
            })
        })
        .collect()
}

fn overlay(base: Vec<HighlightSpan>, top: Vec<HighlightSpan>) -> Vec<HighlightSpan> {
    if top.is_empty() {
        return base;
    }
    let mut out = Vec::with_capacity(base.len() + top.len());
    let mut first = 0;
    for span in base {
        while first < top.len() && top[first].end <= span.start {
            first += 1;
        }
        let mut from = span.start;
        for cover in top[first..].iter().take_while(|cover| cover.start < span.end) {
            if cover.start > from {
                out.push(HighlightSpan { start: from, end: cover.start, kind: span.kind });
            }
            from = from.max(cover.end);
        }
        if from < span.end {
            out.push(HighlightSpan { start: from, end: span.end, kind: span.kind });
        }
    }
    out.extend(top);
    out.sort_by_key(|s| s.start);
    out
}

fn add_usage(usage: &mut Vec<(&'static str, usize)>, lang: &'static str, bytes: usize) {
    match usage.iter_mut().find(|(name, _)| *name == lang) {
        Some((_, total)) => *total += bytes,
        None => usage.push((lang, bytes)),
    }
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
        ("openscad", "cube(1);\n"),
        ("scad", "cube(1);\n"),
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
        assert!(shared("rust", "rs"), "a name the grammar goes by reaches the same configuration");
        assert!(!shared("rust", "c"), "rust and c are compiled apart, so sharing is told apart from it");
    }

    #[test]
    fn every_supported_language_has_a_definition() {
        for (lang, _) in SAMPLES {
            assert!(resolve(lang).is_some(), "no definition for {lang}");
        }
    }

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    fn ambiguous(table: &[Grammar]) -> Vec<&'static str> {
        let mut seen: Vec<&'static str> = Vec::new();
        let mut twice = Vec::new();
        for name in table.iter().flat_map(|g| std::iter::once(g.name).chain(g.aliases.iter().copied())) {
            match seen.contains(&name) {
                true => twice.push(name),
                false => seen.push(name),
            }
        }
        twice
    }

    #[test]
    fn every_name_belongs_to_one_grammar_so_a_menu_of_them_repeats_nothing() {
        let rust = grammar_named("rust").expect("the rust grammar");
        let table_with_a_shared_alias = [
            Grammar { name: "rust", aliases: &["rs"], def: rust.def },
            Grammar { name: "rustlang", aliases: &["rs"], def: rust.def },
        ];
        is(
            (ambiguous(GRAMMARS), ambiguous(&table_with_a_shared_alias)),
            (Vec::new(), vec!["rs"]),
            "the names given more than once in the bundled table, then in one where two grammars claim rs",
        )
        .expect("no name or alias is given to two grammars, so every name finds one grammar and the list of names holds each once");
    }

    #[test]
    fn a_label_finds_its_grammar_by_every_name_it_goes_by_and_by_its_extension() {
        let found = |labels: &[&str]| labels.iter().map(|l| resolve(l)).collect::<Vec<_>>();
        is(
            found(&["sexp", "s-expression", "sexpr", "scheme", "scm", "SEXP", "kicad", "kicad_mod", "kicad_pcb", "KiCad"]),
            vec![Some("sexp"); 10],
            "every name the s-expression grammar goes by",
        )
        .expect("each of an s-expression's names, in any case, reaches the one s-expression grammar");
        is(
            found(&["main.rs", "styles.min.css", "sexpression", "markdown", ""]),
            vec![Some("rust"), Some("css"), None, None, None],
            "a file name, a dotted name, a near miss, a language with no grammar, and nothing",
        )
        .expect("a name with dots is found by what follows the last one, and a name no grammar goes by finds none");
    }

    fn kinds_of(spans: &[HighlightSpan], src: &str, needle: &str) -> Vec<Option<&'static str>> {
        src.match_indices(needle)
            .map(|(at, _)| {
                spans
                    .iter()
                    .find(|s| s.start <= at && at < s.end)
                    .map(|s| HIGHLIGHT_NAMES[s.kind as usize])
            })
            .collect()
    }

    fn auto(_: usize) -> Choice {
        Choice::Auto
    }

    #[test]
    fn a_style_element_is_coloured_as_css_and_the_same_words_outside_one_are_not() {
        let src = "<style>a { color: red; }</style>\n<p>a { color: red; }</p>\n";
        is(kinds_of(&highlight(src, "html", &auto).spans, src, "color"), vec![Some("property"), None], "color inside a style element, then inside a paragraph")
            .expect("the style element's text is highlighted as CSS, and a paragraph's text is not CSS however it reads");
    }

    #[test]
    fn a_section_is_named_where_its_text_starts_and_an_injection_with_no_grammar_is_not_a_section() {
        let src = "<style>p{}</style><script>let r = /x/; // note\n</script>";
        let script = src.find("let").expect("the script's text");
        is(
            highlight(src, "html", &auto).sections,
            vec![
                Section { start: 7, detected: "css", shown: Some("css") },
                Section { start: script, detected: "javascript", shown: Some("javascript") },
            ],
            "the sections of a page with a style, and a script holding a regex and a comment",
        )
        .expect("the style and the script are sections, and the regex and the comment JavaScript would inject are not, having no grammar here");
    }

    #[test]
    fn a_pick_draws_its_section_in_the_picked_language_and_leaves_the_others() {
        let src = "<script>let a = 1;</script><script>let b = 2;</script>";
        let second = src.rfind("let").expect("the second script's text");
        let pick = move |start: usize| if start == second { Choice::Lang("css") } else { Choice::Auto };
        let picked = highlight(src, "html", &pick);
        is(
            (kinds_of(&picked.spans, src, "let"), picked.sections.iter().map(|s| (s.detected, s.shown)).collect::<Vec<_>>()),
            (vec![Some("keyword"), Some("tag")], vec![("javascript", Some("javascript")), ("javascript", Some("css"))]),
            "let in each script, and each script's language as found and as drawn, with the second picked as CSS",
        )
        .expect("the picked script is drawn as CSS, where let is a tag name, and the other script stays JavaScript");
    }

    #[test]
    fn a_tagged_template_is_one_section_across_its_interpolations_and_an_untagged_one_is_none() {
        let tagged = "const s = css`a { color: ${c}; } b { color: red; }`;";
        let found = highlight(tagged, "javascript", &auto);
        is(
            (kinds_of(&found.spans, tagged, "color"), found.sections.len()),
            (vec![Some("property"), Some("property")], 1),
            "color on each side of an interpolation in a css template, and how many sections it makes",
        )
        .expect("both halves of the template are one CSS section, so color is a property on both sides");
        let untagged = "const s = `a { color: red; }`;";
        let plain = highlight(untagged, "javascript", &auto);
        is(
            (kinds_of(&plain.spans, untagged, "color"), plain.sections.len()),
            (vec![Some("string")], 0),
            "color in a template with no tag, and how many sections it makes",
        )
        .expect("a template with no tag names no language, so it stays a string and is no section");
    }

    #[test]
    fn a_section_set_to_none_is_drawn_as_its_host_draws_it() {
        let tagged = "const s = css`a { color: red; }`;";
        let drawn = |choice: Choice| {
            let found = highlight(tagged, "javascript", &|_| choice);
            (kinds_of(&found.spans, tagged, "color"), found.sections.iter().map(|s| s.shown).collect::<Vec<_>>(), found.usage)
        };
        let template = "a { color: red; }".len();
        is(
            (drawn(Choice::Auto), drawn(Choice::None)),
            (
                (vec![Some("property")], vec![Some("css")], vec![("css", template), ("javascript", tagged.len() - template)]),
                (vec![Some("string")], vec![None], vec![("javascript", tagged.len())]),
            ),
            "color in a css template, the template's language as drawn, and the bytes in each language, left on auto and then set to none",
        )
        .expect("a section set to none is still a section, but is drawn in no language of its own, so JavaScript's string colour shows and its bytes count as JavaScript");
    }

    #[test]
    fn only_a_grammar_that_can_hold_another_language_parses_twice() {
        let looks = |lang: &str| config(lang).expect("a bundled grammar").injections.is_some();
        is(
            ["html", "javascript", "php", "lua", "rust", "zig", "css"].map(looks),
            [true, true, true, true, false, false, false],
            "whether each grammar looks for sections: HTML, JavaScript, PHP and Lua can hold another language, Rust injects only itself, Zig injects only comments, and CSS injects nothing",
        )
        .expect("a grammar whose injections name only itself or languages with no grammar here is never parsed a second time");
    }

    #[test]
    fn the_bytes_of_each_language_are_counted_as_drawn() {
        let src = "<style>p{}</style>";
        let as_javascript = |_: usize| Choice::Lang("javascript");
        is(
            (highlight(src, "html", &auto).usage, highlight(src, "html", &as_javascript).usage),
            (vec![("css", 3), ("html", 15)], vec![("javascript", 3), ("html", 15)]),
            "the bytes in each language for a page with a three-byte style, as found, then drawn as JavaScript",
        )
        .expect("the style's three bytes count for the language they are drawn in, and the tags around them for HTML");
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
    fn an_openscad_call_is_coloured_by_what_it_calls_and_a_plain_name_as_a_value() {
        let src = "module profile(d) {\n    polygon(sin(d) * d_mid);\n}\nprofile(1);\n";
        let spans = highlight_source(src, "scad");
        is(
            (
                kinds_of(&spans, src, "profile"),
                kinds_of(&spans, src, "polygon"),
                kinds_of(&spans, src, "sin"),
                kinds_of(&spans, src, "d_mid"),
            ),
            (vec![Some("function"), Some("function")], vec![Some("function.builtin")], vec![Some("function.builtin")], vec![Some("variable")]),
            "a module's name where it is made and where it is called, a built-in module, a built-in function, and a name in a value",
        )
        .expect("a module of the file's own is a function, OpenSCAD's own modules and functions are built-ins, and any other name is a value");
    }

    mod from_an_openscad_call_is_coloured_by_what_it_calls_and_a_plain_name_as_a_value {
        use super::*;

        #[test]
        fn a_star_before_a_call_is_a_modifier_and_a_star_between_two_values_multiplies() {
            let src = "*cube(1);\nx = a * b;\n";
            is(kinds_of(&highlight_source(src, "scad"), src, "*"), vec![Some("keyword"), Some("operator")], "the star that disables a call, then the star in a product")
                .expect("a star ahead of a call is the modifier that disables it, and the same star between two values is multiplication");
        }

        #[test]
        fn a_special_variable_is_a_builtin_and_the_same_name_without_its_dollar_is_a_value() {
            let src = "cube(1, $fn = fn);\n";
            is(kinds_of(&highlight_source(src, "scad"), src, "fn"), vec![Some("variable.builtin"), Some("variable")], "$fn, then fn")
                .expect("a name with a dollar is one of OpenSCAD's special variables, and the bare name is an ordinary value");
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
