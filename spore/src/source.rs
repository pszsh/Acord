use std::ops::Range;

use tree_sitter::{Node, Parser, Tree};

const BUILT_IN: [&str; 22] = [
    "allow", "cfg", "cfg_attr", "cold", "deny", "deprecated", "doc", "expect", "export_name", "forbid", "inline", "link_section",
    "must_use", "no_mangle", "optimize", "rustfmt", "target_feature", "track_caller", "unsafe", "warn", "clippy", "coverage",
];

fn parsed(text: &str) -> Result<Tree, String> {
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into()).map_err(|e| format!("spore's Rust grammar did not load: {e}"))?;
    let tree = parser.parse(text, None).ok_or("the file did not parse")?;
    match tree.root_node().has_error() {
        true => Err("the file does not parse".to_string()),
        false => Ok(tree),
    }
}

pub fn parses(text: &str) -> bool {
    parsed(text).is_ok()
}

fn text_of<'t>(node: Node, text: &'t str) -> &'t str {
    &text[node.byte_range()]
}

fn name_of<'t>(function: Node, text: &'t str) -> &'t str {
    function.child_by_field_name("name").map(|name| text_of(name, text)).unwrap_or("")
}

fn has_descendant(node: Node, kind: &str) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|child| child.kind() == kind || has_descendant(child, kind))
}

fn is_generic(node: Node) -> bool {
    let Some(parameters) = node.child_by_field_name("type_parameters") else { return false };
    let mut cursor = parameters.walk();
    parameters.named_children(&mut cursor).any(|parameter| !parameter.kind().contains("lifetime"))
}

fn attributes<'t>(item: Node, text: &'t str) -> Vec<&'t str> {
    let mut found = Vec::new();
    let mut previous = item.prev_sibling();
    while let Some(sibling) = previous {
        match sibling.kind() {
            "attribute_item" => found.push(text_of(sibling, text)),
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        previous = sibling.prev_sibling();
    }
    found
}

fn attribute_name(attribute: &str) -> &str {
    let inner = attribute.trim_start_matches("#[").trim_end_matches(']').trim();
    let end = inner.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(inner.len());
    &inner[..end]
}

fn inlined(attribute: &str) -> bool {
    attribute_name(attribute) == "inline" && !attribute.contains("never")
}

fn copied_elsewhere(function: Node, text: &str) -> Option<String> {
    let name = name_of(function, text);
    if attributes(function, text).iter().any(|attribute| inlined(attribute)) {
        return Some(format!("`{name}` is #[inline]"));
    }
    if is_generic(function) || function.child_by_field_name("parameters").is_some_and(|p| has_descendant(p, "abstract_type")) {
        return Some(format!("`{name}` is generic"));
    }
    let mut container = function.parent();
    while let Some(node) = container {
        match node.kind() {
            "impl_item" if is_generic(node) => return Some(format!("`{name}` is a method of a generic impl")),
            "trait_item" => return Some(format!("`{name}` is a trait's default method")),
            _ => {}
        }
        container = node.parent();
    }
    None
}

fn refusal(function: Node, text: &str) -> Option<String> {
    let name = name_of(function, text);
    if let Some(why) = copied_elsewhere(function, text) {
        return Some(why);
    }
    let mut cursor = function.walk();
    let modifiers = function.children(&mut cursor).find(|child| child.kind() == "function_modifiers").map(|m| text_of(m, text)).unwrap_or("");
    if modifiers.split_whitespace().any(|word| word == "const") {
        return Some(format!("`{name}` is a const fn"));
    }
    if modifiers.split_whitespace().any(|word| word == "async") {
        return Some(format!("`{name}` is async"));
    }
    if function.child_by_field_name("return_type").is_some_and(|r| r.kind() == "abstract_type" || has_descendant(r, "abstract_type")) {
        return Some(format!("`{name}` returns impl Trait"));
    }
    attributes(function, text)
        .into_iter()
        .find(|attribute| !BUILT_IN.contains(&attribute_name(attribute)))
        .map(|attribute| format!("`{name}` sits under the attribute {attribute}"))
}

fn holding(tree: &Tree, text: &str, edit: &Range<usize>) -> Result<Range<usize>, String> {
    let mut node = tree.root_node().descendant_for_byte_range(edit.start, edit.end).ok_or("the edit is outside the file")?;
    loop {
        if node.kind() == "function_item"
            && let Some(body) = node.child_by_field_name("body")
            && body.start_byte() < edit.start
            && edit.end < body.end_byte()
        {
            return match refusal(node, text) {
                Some(why) => Err(why),
                None => Ok(node.byte_range()),
            };
        }
        node = node.parent().ok_or("the edit is outside every function's body")?;
    }
}

fn functions_from<'t>(node: Node<'t>, start: usize, found: &mut Vec<Node<'t>>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.end_byte() <= start {
            continue;
        }
        if child.kind() == "function_item" && child.start_byte() >= start {
            found.push(child);
        }
        functions_from(child, start, found);
    }
}

fn edited(before: &str, after: &str) -> (usize, usize, usize) {
    let common = before.bytes().zip(after.bytes()).take_while(|(a, b)| a == b).count();
    let start = (0..=common).rev().find(|at| before.is_char_boundary(*at) && after.is_char_boundary(*at)).unwrap_or(0);
    let limit = before.len().min(after.len()) - start;
    let tail = before.bytes().rev().zip(after.bytes().rev()).take(limit).take_while(|(a, b)| a == b).count();
    let tail = (0..=tail).rev().find(|t| before.is_char_boundary(before.len() - t) && after.is_char_boundary(after.len() - t)).unwrap_or(0);
    (start, before.len() - tail, after.len() - tail)
}

pub fn reach(before: &str, after: &str) -> Result<Vec<Range<usize>>, String> {
    let (start, before_end, after_end) = edited(before, after);
    if start == before_end && start == after_end {
        return Ok(Vec::new());
    }
    let old = holding(&parsed(before)?, before, &(start..before_end))?;
    let tree = parsed(after)?;
    let new = holding(&tree, after, &(start..after_end))?;
    if old.start != new.start {
        return Err("the edit spans more than one function's body".to_string());
    }
    let mut places = vec![new];
    if before[start..before_end].matches('\n').count() != after[start..after_end].matches('\n').count() {
        let mut below = Vec::new();
        functions_from(tree.root_node(), after_end, &mut below);
        if let Some(why) = below.iter().find_map(|function| copied_elsewhere(*function, after)) {
            return Err(format!("the edit moves the lines of {}", why.replacen("` is", "`, which is", 1)));
        }
        if !below.is_empty() {
            places.push(after_end..after.len());
        }
    }
    Ok(places)
}

fn impl_type<'t>(item: Node, text: &'t str) -> &'t str {
    let named = item.child_by_field_name("type").map(|t| text_of(t, text)).unwrap_or("");
    named.split('<').next().unwrap_or(named).trim()
}

fn child_named<'n>(container: Node<'n>, text: &str, kinds: &[&str], name: &str) -> Option<Node<'n>> {
    let mut cursor = container.walk();
    container.named_children(&mut cursor).find(|child| {
        kinds.contains(&child.kind())
            && match child.kind() {
                "impl_item" => impl_type(*child, text) == name,
                _ => child.child_by_field_name("name").is_some_and(|n| text_of(n, text) == name),
            }
    })
}

pub fn function_range(text: &str, path: &str) -> Result<Range<usize>, String> {
    let tree = parsed(text)?;
    let segments: Vec<&str> = path.split("::").collect();
    let (last, outer) = segments.split_last().ok_or("an empty path names no function")?;
    let mut container = tree.root_node();
    for segment in outer {
        let item = child_named(container, text, &["mod_item", "impl_item"], segment).ok_or_else(|| format!("the source has no `{segment}` holding `{path}`"))?;
        container = item.child_by_field_name("body").ok_or_else(|| format!("`{segment}` has no body"))?;
    }
    child_named(container, text, &["function_item"], last).map(|function| function.byte_range()).ok_or_else(|| format!("the source has no function `{path}`"))
}
