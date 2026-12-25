use serde::{Serialize, Deserialize};

pub const EXTENSION: &str = "a";

const ENABLED: [&str; 12] =
    ["i64", "f64", "dynamic", "rust", "units", "spice", "metric", "si", "SI", "bignum", "ring", "scinote"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LineKind {
    Markdown,
    Cordial,
    Eval,
    Comment,
    Doc,
    Style,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassifiedLine {
    pub index: usize,
    pub kind: LineKind,
    pub content: String,
    pub nested: bool,
}

pub fn classify_line(index: usize, raw: &str) -> ClassifiedLine {
    let trimmed = raw.trim();

    let kind = if trimmed.starts_with("/=") || trimmed.starts_with("println!(") {
        LineKind::Eval
    } else if (trimmed.starts_with("///") && !trimmed.starts_with("////")) || trimmed.starts_with("//*") {
        LineKind::Doc
    } else if trimmed.starts_with("//") {
        LineKind::Comment
    } else if trimmed.starts_with("\\\\") || is_cordial(trimmed) {
        LineKind::Cordial
    } else {
        LineKind::Markdown
    };

    ClassifiedLine {
        index,
        kind,
        content: raw.to_string(),
        nested: false,
    }
}

fn is_cordial(line: &str) -> bool {
    if let Some(rest) = line.strip_prefix("let ").or_else(|| line.strip_prefix("const ")) {
        if let Some(colon_pos) = rest.find(':') {
            let before_colon = rest[..colon_pos].trim();
            if is_ident(before_colon) {
                let after_colon = &rest[colon_pos + 1..];
                if after_colon.contains('=') {
                    return true;
                }
            }
        }
        if let Some(eq_pos) = rest.find('=') {
            let after_eq = rest.as_bytes().get(eq_pos + 1);
            if after_eq != Some(&b'=') {
                let name = rest[..eq_pos].trim();
                // accepts plain bindings, solve macros, and function-def short forms.
                if is_ident(name) || is_assignment_target(name) {
                    return true;
                }
            }
        }
        return false;
    }

    if line.starts_with("while ") || line.starts_with("while(") { return true; }
    if line.starts_with("fn ") { return true; }
    if let Some(rest) = line.strip_prefix("pub ")
        && (rest.starts_with("fn ")
            || rest.starts_with("Struct ")
            || rest.starts_with("struct ")
            || rest.starts_with("enum ")
            || rest.starts_with("trait "))
    {
        return true;
    }
    if line.starts_with("impl ") { return true; }
    if line.starts_with("trait ") { return true; }
    if line.starts_with("Struct ") || line.starts_with("struct ") { return true; }
    if line.starts_with("enum ") { return true; }
    if line.starts_with("if ") || line.starts_with("if(") { return true; }
    if line.starts_with("else ") || line == "else" || line.starts_with("else{") { return true; }
    if line.starts_with("for ") { return true; }
    if line.starts_with("return ") || line == "return" { return true; }
    if let Some(rest) = line.strip_prefix("use ")
        && is_ident(rest.trim().split("::").next().unwrap_or(""))
    {
        return true;
    }
    if is_enable(line) { return true; }
    if line == "}" || line.starts_with("} ") { return true; }

    if let Some(eq_pos) = line.find('=') && eq_pos > 0 {
        let before = &line[..eq_pos];
        let compound = ["<<", ">>", "+", "-", "*", "/", "%", "^", "&", "|"].into_iter().find_map(|op| before.strip_suffix(op));
        if let Some(target) = compound
            && line.as_bytes().get(eq_pos + 1) != Some(&b'=')
            && (is_assignment_target(target.trim()) || is_path_target(target.trim()))
        {
            return true;
        }
        let after_eq = line.as_bytes().get(eq_pos + 1);
        if after_eq != Some(&b'=') && !before.ends_with('!') && !before.ends_with('<') && !before.ends_with('>') {
            let candidate = before.trim();
            if is_assignment_target(candidate) || is_path_target(candidate) {
                return true;
            }
        }
    }

    false
}

fn is_enable(line: &str) -> bool {
    let mut words = line.split_whitespace();
    matches!(words.next(), Some("enable" | "disable"))
        && words.next().is_some_and(|name| ENABLED.contains(&name))
        && words.next().is_none()
}

fn is_assignment_target(s: &str) -> bool {
    if is_ident(s) {
        return true;
    }
    if let Some(paren) = s.find('(') {
        let name = &s[..paren];
        if is_ident(name) && s.ends_with(')') {
            return true;
        }
    }
    // @-prefixed cell-ref targets; validity checked downstream by the parser.
    if let Some(rest) = s.strip_prefix('@')
        && let Some(first) = rest.chars().next()
        && (first.is_alphabetic() || first == '_')
    {
        return true;
    }
    false
}

fn is_path_target(s: &str) -> bool {
    let head = s.find(['.', '[']).unwrap_or(s.len());
    if head == s.len() || !is_ident(&s[..head]) {
        return false;
    }
    let mut rest = &s[head..];
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('.') {
            let end = after.find(['.', '[']).unwrap_or(after.len());
            if !is_ident(&after[..end]) {
                return false;
            }
            rest = &after[end..];
        } else if rest.starts_with('[') {
            let Some(close) = closing_bracket(rest) else { return false };
            if rest[1..close].trim().is_empty() {
                return false;
            }
            rest = &rest[close + 1..];
        } else {
            return false;
        }
    }
    true
}

fn closing_bracket(s: &str) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in s.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn is_ident(s: &str) -> bool {
    if s.is_empty() { return false; }
    let mut chars = s.chars();
    let first = chars.next().unwrap();
    if !first.is_alphabetic() && first != '_' { return false; }
    chars.all(|c| c.is_alphanumeric() || c == '_')
}

pub fn classify_document(text: &str) -> Vec<ClassifiedLine> {
    classify_document_with(text, |_| None)
}

pub fn cordial_source(text: &str) -> String {
    cordial_source_with(text, |_| None)
}

pub fn cordial_source_with(
    text: &str,
    classify_override: impl Fn(&str) -> Option<bool>,
) -> String {
    classify_document_with(text, classify_override)
        .into_iter()
        .map(|cl| match cl.kind {
            LineKind::Cordial => cl.content,
            _ => String::new(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// classifies a document, letting a caller override the Cordial/Markdown verdict per line.
/// the override feeds the same decision point as the built-in classifier, so brace tracking
/// engages for overridden Cordial openers and multi-line blocks follow. the `/=` eval sigil
/// is never overridable.
pub fn classify_document_with(
    text: &str,
    classify_override: impl Fn(&str) -> Option<bool>,
) -> Vec<ClassifiedLine> {
    let mut result = Vec::new();
    let mut comment_depth: usize = 0;
    let mut in_doc_block = false;
    let mut in_inline_doc = false;
    let mut brace_depth: i32 = 0;
    let mut paren_depth: i32 = 0;
    let lines: Vec<&str> = text.lines().collect();
    let styles = crate::markup::style_blocks(&lines);

    for (i, line) in lines.iter().copied().enumerate() {
        let nested = brace_depth > 0 || paren_depth > 0 || in_inline_doc;
        if styles.iter().any(|block| block.contains(&i)) {
            result.push(ClassifiedLine { index: i, kind: LineKind::Style, content: line.to_string(), nested });
            continue;
        }
        let was_in_comment = comment_depth > 0;
        let was_in_doc = in_doc_block;
        let was_in_inline_doc = in_inline_doc;
        (comment_depth, in_doc_block) = scan_blocks(line, comment_depth, in_doc_block);
        if line.matches("\\\\\\").count() % 2 == 1 { in_inline_doc = !in_inline_doc; }
        let trimmed = line.trim();

        if was_in_comment || trimmed.starts_with("/*") {
            result.push(ClassifiedLine { index: i, kind: LineKind::Comment, content: line.to_string(), nested });
        } else if was_in_doc || trimmed.starts_with("//*") {
            result.push(ClassifiedLine { index: i, kind: LineKind::Doc, content: line.to_string(), nested });
        } else if brace_depth > 0 || paren_depth > 0 || was_in_inline_doc || in_inline_doc {
            let (braces, parens) = delimiter_delta(line, was_in_inline_doc);
            brace_depth = (brace_depth + braces).max(0);
            paren_depth = (paren_depth + parens).max(0);
            result.push(ClassifiedLine { index: i, kind: LineKind::Cordial, content: line.to_string(), nested });
        } else {
            let base = ClassifiedLine { nested, ..classify_line(i, line) };
            let cl = if base.kind == LineKind::Eval {
                base
            } else {
                match classify_override(line.trim()) {
                    Some(true) => ClassifiedLine { index: i, kind: LineKind::Cordial, content: line.to_string(), nested },
                    Some(false) => ClassifiedLine { index: i, kind: LineKind::Markdown, content: line.to_string(), nested },
                    None => base,
                }
            };
            if cl.kind == LineKind::Cordial {
                let (braces, parens) = delimiter_delta(line, was_in_inline_doc);
                brace_depth = (brace_depth + braces).max(0);
                paren_depth = (paren_depth + parens).max(0);
            }
            result.push(cl);
        }
    }

    result
}

pub(crate) fn delimiter_delta(line: &str, starts_in_doc: bool) -> (i32, i32) {
    let bytes = line.as_bytes();
    let mut braces = 0;
    let mut parens = 0;
    let mut in_string = false;
    let mut i = 0;
    if starts_in_doc {
        i = match closing_backslashes(bytes, 0, 3) {
            Some(at) => at + 3,
            None => bytes.len(),
        };
    }
    while i < bytes.len() {
        match bytes[i] {
            b'"' => in_string = !in_string,
            b'\\' if in_string => i += 1,
            _ if in_string => {}
            b'/' if bytes.get(i + 1) == Some(&b'/') => break,
            b'\\' if bytes.get(i + 1) == Some(&b'\\') => {
                let width = if bytes.get(i + 2) == Some(&b'\\') { 3 } else { 2 };
                match closing_backslashes(bytes, i + width, width) {
                    Some(at) => i = at + width - 1,
                    None if width == 3 => break,
                    None => i += 1,
                }
            }
            b'{' => braces += 1,
            b'}' => braces -= 1,
            b'(' | b'[' => parens += 1,
            b')' | b']' => parens -= 1,
            _ => {}
        }
        i += 1;
    }
    (braces, parens)
}

fn closing_backslashes(bytes: &[u8], from: usize, width: usize) -> Option<usize> {
    (from..bytes.len().saturating_sub(width - 1)).find(|&j| bytes[j..j + width].iter().all(|b| *b == b'\\'))
}

fn scan_blocks(line: &str, mut depth: usize, mut in_doc: bool) -> (usize, bool) {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len.saturating_sub(1) {
        if bytes[i] == b'/' && bytes[i + 1] == b'/' && bytes.get(i + 2) == Some(&b'*') {
            in_doc = true;
            i += 3;
        } else if bytes[i] == b'*' && bytes[i + 1] == b'/' && bytes.get(i + 2) == Some(&b'/') {
            in_doc = false;
            i += 3;
        } else if bytes[i] == b'/' && bytes[i + 1] == b'*' {
            depth += 1;
            i += 2;
        } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            depth = depth.saturating_sub(1);
            i += 2;
        } else if depth == 0 && !in_doc && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            break;
        } else {
            i += 1;
        }
    }
    (depth, in_doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(source: &str) -> Vec<LineKind> {
        classify_document(source).into_iter().map(|l| l.kind).collect()
    }

    #[test]
    fn markdown_line() {
        let c = classify_line(0, "# Hello World");
        assert_eq!(c.kind, LineKind::Markdown);
    }

    #[test]
    fn eval_line() {
        let c = classify_line(0, "/= 2 + 3");
        assert_eq!(c.kind, LineKind::Eval);
    }

    #[test]
    fn comment_line() {
        let c = classify_line(0, "// this is a comment");
        assert_eq!(c.kind, LineKind::Comment);
    }

    #[test]
    fn let_binding() {
        let c = classify_line(0, "let x = 5");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn variable_assignment() {
        let c = classify_line(0, "x = 5");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn a_field_or_element_assignment_is_cordial() {
        for line in ["p.x = 10", "arr[1] = 20", "node.pose.pos.x = 5", "grid[i][j] = 0", "xs[ys[0]] = 1"] {
            assert_eq!((line, classify_line(0, line).kind), (line, LineKind::Cordial));
        }
    }

    #[test]
    fn a_path_that_is_not_an_assignment_target_stays_markdown() {
        for line in ["p.x == 10", "the p.x value = 10", "arr[] = 1", "arr[1 = 2", "1.5 = half", "p. = 3"] {
            assert_eq!((line, classify_line(0, line).kind), (line, LineKind::Markdown));
        }
    }

    #[test]
    fn function_def() {
        let c = classify_line(0, "f(x) = x^2");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn plain_text() {
        let c = classify_line(0, "Some notes about the project");
        assert_eq!(c.kind, LineKind::Markdown);
    }

    #[test]
    fn let_prose_not_cordial() {
        let c = classify_line(0, "let us consider something");
        assert_eq!(c.kind, LineKind::Markdown);
    }

    #[test]
    fn let_without_equals_not_cordial() {
        let c = classify_line(0, "let me explain");
        assert_eq!(c.kind, LineKind::Markdown);
    }

    #[test]
    fn single_line_block_comment() {
        let lines = classify_document("/* hello */");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].kind, LineKind::Comment);
    }

    #[test]
    fn multiline_block_comment() {
        let lines = classify_document("/* start\nmiddle\nend */\nlet x = 5");
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].kind, LineKind::Comment);
        assert_eq!(lines[1].kind, LineKind::Comment);
        assert_eq!(lines[2].kind, LineKind::Comment);
        assert_eq!(lines[3].kind, LineKind::Cordial);
    }

    #[test]
    fn block_comment_then_code() {
        let lines = classify_document("/* comment */\n/= 2 + 3");
        assert_eq!(lines[0].kind, LineKind::Comment);
        assert_eq!(lines[1].kind, LineKind::Eval);
    }

    #[test]
    fn nested_block_comments() {
        let lines = classify_document("/* outer /* inner */ still comment */\nlet x = 5");
        assert_eq!(lines[0].kind, LineKind::Comment);
        assert_eq!(lines[1].kind, LineKind::Cordial);
    }

    #[test]
    fn nested_multiline_block_comments() {
        let doc = "/* outer\n/* inner */\nstill in outer\n*/\nlet x = 5";
        let lines = classify_document(doc);
        assert_eq!(lines[0].kind, LineKind::Comment);
        assert_eq!(lines[1].kind, LineKind::Comment);
        assert_eq!(lines[2].kind, LineKind::Comment);
        assert_eq!(lines[3].kind, LineKind::Comment);
        assert_eq!(lines[4].kind, LineKind::Cordial);
    }

    #[test]
    fn a_block_doc_line_is_a_doc() {
        let lines = classify_document("//* Adds two numbers. *//\nfn add(a, b) { a + b }");
        assert_eq!(lines[0].kind, LineKind::Doc);
        assert_eq!(lines[1].kind, LineKind::Cordial);
    }

    #[test]
    fn a_block_comment_line_is_a_comment() {
        let lines = classify_document("/* Adds two numbers. */\nfn add(a, b) { a + b }");
        assert_eq!(lines[0].kind, LineKind::Comment);
        assert_eq!(lines[1].kind, LineKind::Cordial);
    }

    #[test]
    fn every_line_inside_a_block_doc_is_a_doc() {
        assert_eq!(
            kinds("//* Adds two numbers.\nIt takes any two.\n*//\nlet x = 5"),
            vec![LineKind::Doc, LineKind::Doc, LineKind::Doc, LineKind::Cordial],
        );
    }

    #[test]
    fn every_line_inside_a_block_comment_is_a_comment() {
        assert_eq!(
            kinds("/* Adds two numbers.\nIt takes any two.\n*/\nlet x = 5"),
            vec![LineKind::Comment, LineKind::Comment, LineKind::Comment, LineKind::Cordial],
        );
    }

    #[test]
    fn every_line_inside_a_multiline_inline_doc_is_cordial() {
        let doc = concat!("let x = 1 ", r"\\\ note", "\n", r"that goes on \\\", "\n", "let y = 2");
        assert_eq!(kinds(doc), vec![LineKind::Cordial, LineKind::Cordial, LineKind::Cordial]);
        assert_eq!(
            kinds("let x = 1\nthat goes on\nlet y = 2"),
            vec![LineKind::Cordial, LineKind::Markdown, LineKind::Cordial],
        );
    }

    #[test]
    fn a_paren_in_a_comment_opens_nothing() {
        assert_eq!(kinds("let x = 1 // (note\nprose"), vec![LineKind::Cordial, LineKind::Markdown]);
        assert_eq!(kinds("let x = (1 +\n2)"), vec![LineKind::Cordial, LineKind::Cordial]);
    }

    #[test]
    fn a_line_that_opens_an_inline_doc_is_cordial() {
        assert_eq!(classify_line(0, "\\\\ twice n \\\\").kind, LineKind::Cordial);
        assert_eq!(classify_line(0, "\\\\\\ twice n \\\\\\").kind, LineKind::Cordial);
    }

    #[test]
    fn prose_that_names_no_cordial_is_markdown() {
        assert_eq!(classify_line(0, "twice n").kind, LineKind::Markdown);
    }

    #[test]
    fn while_line() {
        let c = classify_line(0, "while (i < 10) {");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn fn_line() {
        let c = classify_line(0, "fn add(a, b) {");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn closing_brace() {
        let c = classify_line(0, "}");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn while_block_body_classified() {
        let doc = "while (x > 0) {\n    x = x - 1\n}";
        let lines = classify_document(doc);
        assert_eq!(lines[0].kind, LineKind::Cordial);
        assert_eq!(lines[1].kind, LineKind::Cordial);
        assert_eq!(lines[2].kind, LineKind::Cordial);
    }

    #[test]
    fn fn_block_body_classified() {
        let doc = "fn add(a, b) {\n    a + b\n}";
        let lines = classify_document(doc);
        assert_eq!(lines[0].kind, LineKind::Cordial);
        assert_eq!(lines[1].kind, LineKind::Cordial);
        assert_eq!(lines[2].kind, LineKind::Cordial);
    }

    #[test]
    fn let_with_type_annotation() {
        let c = classify_line(0, "let x: int = 5");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn let_with_bool_type() {
        let c = classify_line(0, "let flag: bool = 1");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn if_line() {
        let c = classify_line(0, "if (x > 5) {");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn else_line() {
        let c = classify_line(0, "} else {");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn for_line() {
        let c = classify_line(0, "for i in arr {");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn return_line() {
        let c = classify_line(0, "return x");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn use_line() {
        let c = classify_line(0, "use calculations");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn use_with_item() {
        let c = classify_line(0, "use budget::ramp");
        assert_eq!(c.kind, LineKind::Cordial);
    }

    #[test]
    fn an_enable_naming_a_feature_is_cordial_and_one_naming_anything_else_is_prose() {
        assert_eq!(classify_line(0, "enable spice").kind, LineKind::Cordial);
        assert_eq!(classify_line(0, "disable i64").kind, LineKind::Cordial);
        assert_eq!(classify_line(0, "enable lights").kind, LineKind::Markdown);
        assert_eq!(classify_line(0, "enable the lights").kind, LineKind::Markdown);
    }

    #[test]
    fn use_prose_not_cordial() {
        let c = classify_line(0, "use a fork to eat");
        assert_eq!(c.kind, LineKind::Markdown);
    }

    #[test]
    fn cordial_source_keeps_only_the_code_and_parses() {
        let note = "# External crates\n\
                    \n\
                    Open this in Acord and every `/=` line should fill in.\n\
                    \n\
                    use crate::libm\n\
                    use crate::libm::expm1\n\
                    \n\
                    **Plain functions — numbers in, numbers out.**\n\
                    \n\
                    /= crate::libm::cbrt(27)
                    \n\
                    let v = crate::glam::Vec3::new(3, 4, 0)\n\
                    \n\
                    fn diagonal(w, h) {\n\
                        return crate::libm::hypot(w, h)\n\
                    }\n";
        let src = cordial_source(note);
        assert!(src.contains("use crate::libm"), "{src}");
        assert!(src.contains("let v = crate::glam::Vec3::new(3, 4, 0)"), "{src}");
        assert!(src.contains("return crate::libm::hypot(w, h)"), "{src}");
        assert!(!src.contains("External crates"), "a heading is not code: {src}");
        assert!(!src.contains("Open this in Acord"), "prose is not code: {src}");
        assert!(!src.contains("Plain functions"), "bold prose is not code: {src}");
        assert!(!src.contains("cbrt"), "an eval line is not compiled: {src}");
        assert_eq!(
            src.lines().count(),
            note.lines().count(),
            "line numbering must survive"
        );
    }

    #[test]
    fn if_block_body_classified() {
        let doc = "if (x > 5) {\n    x = 1\n} else {\n    x = 0\n}";
        let lines = classify_document(doc);
        assert!(lines.iter().all(|l| l.kind == LineKind::Cordial));
    }
}
