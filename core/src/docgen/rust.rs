use tree_sitter::{Node, Parser};

use super::{ItemDoc, ItemKind, MemberDoc, ModuleDoc};
use crate::interp::{inner_doc, Doc};

pub fn rust_module_docs(name: &str, source: &str) -> ModuleDoc {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_rust::LANGUAGE.into())
        .expect("the bundled Rust grammar matches the tree-sitter version");
    let tree = parser.parse(source, None).expect("a parser with a language always yields a tree");
    let lines: Vec<&str> = source.lines().collect();
    let mut items = Vec::new();
    let root = tree.root_node();
    let mut cursor = root.walk();
    for node in root.named_children(&mut cursor) {
        match node.kind() {
            "function_item" => items.push(function(node, source, &lines, None)),
            "struct_item" => items.push(structure(node, source, &lines)),
            "trait_item" => items.push(trait_doc(node, source, &lines)),
            "impl_item" => items.extend(methods(node, source, &lines)),
            _ => {}
        }
    }
    ModuleDoc { name: name.to_string(), lang: "rust".to_string(), doc: inner_doc(source), items }
}

fn text<'a>(node: Node, source: &'a str) -> &'a str {
    &source[node.byte_range()]
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn header(node: Node, body: Option<Node>, source: &str) -> String {
    let end = body.map_or(node.end_byte(), |b| b.start_byte());
    one_line(source[node.start_byte()..end].trim_end_matches(';'))
}

/// skips attributes between the doc lines and the item
fn outer_doc(row: usize, lines: &[&str]) -> Option<String> {
    let mut collected: Vec<String> = Vec::new();
    for line in lines[..row].iter().rev().map(|l| l.trim()) {
        if line.starts_with("#[") {
            continue;
        }
        match line.strip_prefix("///") {
            Some(rest) if !rest.starts_with('/') => {
                collected.push(rest.strip_prefix(' ').unwrap_or(rest).trim_end().to_string());
            }
            _ => break,
        }
    }
    collected.reverse();
    (!collected.is_empty()).then(|| collected.join("\n"))
}

fn member(name: String, ty: Option<String>, doc: Option<String>) -> MemberDoc {
    MemberDoc { name, ty, compiled: None, doc }
}

fn item_doc(kind: ItemKind, name: String, signature: String, doc: Option<String>, members: Vec<MemberDoc>) -> ItemDoc {
    let mut item = ItemDoc::bare(kind, &name, signature, &Doc::default(), members);
    item.doc = doc;
    item
}

fn self_type(written: &str, owner: Option<&str>) -> Option<String> {
    let by_value = written.strip_prefix("mut ").unwrap_or(written);
    let reference = by_value.strip_suffix("self")?;
    Some(format!("{reference}{}", owner?))
}

fn parameters(node: Node, source: &str, owner: Option<&str>) -> Vec<MemberDoc> {
    let Some(list) = node.child_by_field_name("parameters") else { return Vec::new() };
    let mut cursor = list.walk();
    list.named_children(&mut cursor)
        .filter_map(|param| match param.kind() {
            "parameter" => Some(member(
                param.child_by_field_name("pattern").map_or(String::new(), |p| one_line(text(p, source))),
                param.child_by_field_name("type").map(|t| one_line(text(t, source))),
                None,
            )),
            "self_parameter" => {
                let written = one_line(text(param, source));
                let ty = self_type(&written, owner);
                Some(member(written, ty, None))
            }
            _ => None,
        })
        .collect()
}

fn function(node: Node, source: &str, lines: &[&str], owner: Option<&str>) -> ItemDoc {
    let name = node.child_by_field_name("name").map_or(String::new(), |n| text(n, source).to_string());
    let (kind, name) = match owner {
        Some(ty) => (ItemKind::Method, format!("{ty}::{name}")),
        None => (ItemKind::Function, name),
    };
    let signature = header(node, node.child_by_field_name("body"), source);
    let doc = outer_doc(node.start_position().row, lines);
    let mut item = item_doc(kind, name, signature, doc, parameters(node, source, owner));
    item.returns = node
        .child_by_field_name("return_type")
        .map(|t| member(String::new(), Some(one_line(text(t, source))), None));
    item
}

fn structure(node: Node, source: &str, lines: &[&str]) -> ItemDoc {
    let name = node.child_by_field_name("name").map_or(String::new(), |n| text(n, source).to_string());
    let body = node.child_by_field_name("body").filter(|b| b.kind() == "field_declaration_list");
    let members: Vec<MemberDoc> = body
        .map(|list| {
            let mut cursor = list.walk();
            list.named_children(&mut cursor)
                .filter(|f| f.kind() == "field_declaration")
                .map(|field| {
                    member(
                        field.child_by_field_name("name").map_or(String::new(), |n| text(n, source).to_string()),
                        field.child_by_field_name("type").map(|t| one_line(text(t, source))),
                        outer_doc(field.start_position().row, lines),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let signature = match body {
        Some(list) => {
            let fields: Vec<String> = members
                .iter()
                .map(|m| format!("{}: {}", m.name, m.ty.clone().unwrap_or_default()))
                .collect();
            match fields.is_empty() {
                true => format!("{} {{}}", header(node, Some(list), source)),
                false => format!("{} {{ {} }}", header(node, Some(list), source), fields.join(", ")),
            }
        }
        None => header(node, None, source),
    };
    item_doc(ItemKind::Struct, name, signature, outer_doc(node.start_position().row, lines), members)
}

fn trait_doc(node: Node, source: &str, lines: &[&str]) -> ItemDoc {
    let name = node.child_by_field_name("name").map_or(String::new(), |n| text(n, source).to_string());
    let body = node.child_by_field_name("body");
    let methods: Vec<String> = body
        .map(|list| {
            let mut cursor = list.walk();
            list.named_children(&mut cursor)
                .filter(|m| matches!(m.kind(), "function_signature_item" | "function_item"))
                .filter_map(|m| m.child_by_field_name("name").map(|n| text(n, source).to_string()))
                .collect()
        })
        .unwrap_or_default();
    let listed: Vec<String> = methods.iter().map(|m| format!("fn {m}")).collect();
    let signature = match listed.is_empty() {
        true => format!("{} {{}}", header(node, body, source)),
        false => format!("{} {{ {} }}", header(node, body, source), listed.join(", ")),
    };
    let members = methods.into_iter().map(|m| member(m, None, None)).collect();
    item_doc(ItemKind::Trait, name, signature, outer_doc(node.start_position().row, lines), members)
}

fn methods(node: Node, source: &str, lines: &[&str]) -> Vec<ItemDoc> {
    let owner = node.child_by_field_name("type").map_or(String::new(), |t| one_line(text(t, source)));
    let Some(body) = node.child_by_field_name("body") else { return Vec::new() };
    let mut cursor = body.walk();
    body.named_children(&mut cursor)
        .filter(|m| m.kind() == "function_item")
        .map(|m| function(m, source, lines, Some(&owner)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GEOMETRY: &str = concat!(
        "//! Geometry in Rust.\n",
        "\n/// A point.\n#[derive(Debug)]\npub struct Point {\n    \n/// across\n    pub x: f64,\n    pub y: f64,\n}\n",
        "pub trait Shape {\n    fn area(&self) -> f64;\n}\n",
        "\n/// Area of a rectangle.\npub fn area(w: f64, h: f64) -> f64 {\n    w * h\n}\n",
        "impl Point {\n    \n/// Distance from the origin.\n    pub fn len(&self) -> f64 {\n        (self.x * self.x + self.y * self.y).sqrt()\n    }\n}\n",
    );

    fn expected(name: &str, ty: Option<&str>, doc: Option<&str>) -> MemberDoc {
        member(name.into(), ty.map(Into::into), doc.map(Into::into))
    }

    fn returning(mut item: ItemDoc, ty: &str) -> ItemDoc {
        item.returns = Some(expected("", Some(ty), None));
        item
    }

    #[test]
    fn rust_source_reads_into_the_same_model() {
        assert_eq!(
            rust_module_docs("geometry", GEOMETRY),
            ModuleDoc {
                name: "geometry".into(),
                lang: "rust".into(),
                doc: Some("Geometry in Rust.".into()),
                items: vec![
                    item_doc(
                        ItemKind::Struct,
                        "Point".into(),
                        "pub struct Point { x: f64, y: f64 }".into(),
                        Some("A point.".into()),
                        vec![expected("x", Some("f64"), Some("across")), expected("y", Some("f64"), None)],
                    ),
                    item_doc(
                        ItemKind::Trait,
                        "Shape".into(),
                        "pub trait Shape { fn area }".into(),
                        None,
                        vec![expected("area", None, None)],
                    ),
                    returning(
                        item_doc(
                            ItemKind::Function,
                            "area".into(),
                            "pub fn area(w: f64, h: f64) -> f64".into(),
                            Some("Area of a rectangle.".into()),
                            vec![expected("w", Some("f64"), None), expected("h", Some("f64"), None)],
                        ),
                        "f64",
                    ),
                    returning(
                        item_doc(
                            ItemKind::Method,
                            "Point::len".into(),
                            "pub fn len(&self) -> f64".into(),
                            Some("Distance from the origin.".into()),
                            vec![expected("&self", Some("&Point"), None)],
                        ),
                        "f64",
                    ),
                ],
            },
        );
    }

    #[test]
    fn a_self_parameter_takes_the_type_it_is_implemented_on() {
        let source = "impl Gauge {\n    fn read(&self) {}\n    fn set(&mut self) {}\n    fn take(self) {}\n    fn keep(mut self) {}\n}";
        let types: Vec<Option<String>> =
            rust_module_docs("m", source).items.iter().map(|m| m.members[0].ty.clone()).collect();
        assert_eq!(
            types,
            vec![Some("&Gauge".into()), Some("&mut Gauge".into()), Some("Gauge".into()), Some("Gauge".into())],
        );
    }

    #[test]
    fn a_function_without_a_return_type_hands_back_nothing() {
        let docs = rust_module_docs("m", "pub fn f(x: i32) {}\npub fn g(x: i32) -> i32 {\n    x\n}");
        let returned: Vec<Option<String>> =
            docs.items.iter().map(|i| i.returns.as_ref().and_then(|r| r.ty.clone())).collect();
        assert_eq!(returned, vec![None, Some("i32".into())]);
    }

    #[test]
    fn a_plain_comment_above_an_item_is_not_its_doc() {
        let docs = rust_module_docs("m", "// note\npub fn f() {}\n\n//// banner\npub fn g() {}");
        let found: Vec<Option<String>> = docs.items.iter().map(|i| i.doc.clone()).collect();
        assert_eq!(found, vec![None, None]);
    }

    #[test]
    fn rust_markdown_fences_signatures_as_rust() {
        let docs = rust_module_docs("m", "pub fn f(x: i32) -> i32 {\n    x\n}");
        assert_eq!(
            docs.to_markdown(),
            "# m\n\n## Functions\n\n### f\n\n```rust\npub fn f(x: i32) -> i32\n```\n\n**Arguments**\n\n- `x` i32\n\n**Returns**\n\n- i32\n",
        );
    }
}
