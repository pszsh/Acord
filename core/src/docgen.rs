use serde::Serialize;

use crate::doc::{classify_document_with, LineKind};
use crate::interp::ast::tail_ident;
use crate::interp::docs::{
    enum_signature, inner_doc, return_kind, signature_of, struct_signature, trait_signature,
};
use crate::interp::unparse::visibility;

mod rust;
pub use rust::rust_module_docs;
use crate::interp::{CompiledTypes, Diagnostic, Doc, Interpreter, Stmt};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModuleDoc {
    pub name: String,
    pub lang: String,
    pub doc: Option<String>,
    pub items: Vec<ItemDoc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Struct,
    Enum,
    Trait,
    Function,
    Method,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ItemDoc {
    pub kind: ItemKind,
    pub name: String,
    pub signature: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub doc: Option<String>,
    pub members: Vec<MemberDoc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub returns: Option<MemberDoc>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub locals: Vec<MemberDoc>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<ItemDoc>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub implementors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MemberDoc {
    pub name: String,
    pub ty: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compiled: Option<String>,
    pub doc: Option<String>,
}

/// parses without running anything
pub fn module_docs(interp: &Interpreter, name: &str, source: &str) -> Result<ModuleDoc, Diagnostic> {
    let stmts = interp.parse_program_with_hooks(source)?;
    Ok(ModuleDoc {
        name: name.to_string(),
        lang: "cordial".to_string(),
        doc: inner_doc(source),
        items: items_of(&stmts),
    })
}

/// reads only the note's code and doc lines, without running them
pub fn note_docs(interp: &Interpreter, name: &str, text: &str) -> Result<ModuleDoc, Diagnostic> {
    let code: Vec<String> = classify_document_with(text, |line| interp.hook_classify_line(line))
        .into_iter()
        .filter(|line| matches!(line.kind, LineKind::Cordial | LineKind::Doc))
        .map(|line| line.content)
        .collect();
    let code = code.join("\n");
    let stmts = interp.parse_program_with_hooks(&code)?;
    Ok(ModuleDoc {
        name: name.to_string(),
        lang: "cordial".to_string(),
        doc: inner_doc(text),
        items: items_of(&stmts),
    })
}

pub(crate) struct FnShape<'a> {
    pub params: &'a [(String, Option<String>)],
    pub return_type: Option<&'a str>,
    pub body: &'a [Stmt],
    pub doc: &'a Doc,
    pub public: bool,
    pub owner: Option<&'a str>,
}

impl ItemDoc {
    pub(crate) fn bare(kind: ItemKind, name: &str, signature: String, doc: &Doc, members: Vec<MemberDoc>) -> ItemDoc {
        ItemDoc {
            kind,
            name: name.to_string(),
            signature,
            source: None,
            doc: doc.text.clone(),
            members,
            returns: None,
            locals: Vec::new(),
            functions: Vec::new(),
            implementors: Vec::new(),
        }
    }

    pub(crate) fn function(kind: ItemKind, name: &str, short: &str, shape: FnShape, compiled: &[CompiledTypes]) -> ItemDoc {
        let FnShape { params, return_type, body, doc, public, owner } = shape;
        let members = params
            .iter()
            .map(|(param, written)| {
                let ty = written.clone().or_else(|| self_type(param, owner));
                MemberDoc::new(param, ty, compiled_var(compiled, param), doc.member(param))
            })
            .collect();
        let signature = format!("{}{}", visibility(public), signature_of(short, params, return_type, body));
        let mut item = ItemDoc::bare(kind, name, signature, doc, members);
        let tail = tail_ident(body);
        item.returns = (return_kind(return_type, body) != "void").then(|| {
            let ty = return_type.map(str::to_string);
            MemberDoc::new(tail.unwrap_or_default(), ty, compiled_return(compiled), doc.returned(body))
        });
        item.locals = doc
            .locals
            .iter()
            .filter(|(local, _)| doc.returns.is_some() || Some(local.as_str()) != tail)
            .map(|(local, text)| MemberDoc::new(local, let_annotation(body, local), compiled_var(compiled, local), Some(text)))
            .collect();
        item.functions = nested_functions(body);
        item
    }

    pub(crate) fn structure(name: &str, fields: &[(String, Option<String>)], doc: &Doc, public: bool) -> ItemDoc {
        let signature = format!("{}{}", visibility(public), struct_signature(name, fields));
        ItemDoc::bare(ItemKind::Struct, name, signature, doc, members_of(fields, doc))
    }

    pub(crate) fn variants(name: &str, variants: &[String], doc: &Doc, public: bool) -> ItemDoc {
        let signature = format!("{}{}", visibility(public), enum_signature(name, variants));
        let members = variants.iter().map(|v| MemberDoc::new(v, None, None, doc.member(v))).collect();
        ItemDoc::bare(ItemKind::Enum, name, signature, doc, members)
    }

    pub(crate) fn trait_of(name: &str, methods: &[String], doc: &Doc, public: bool) -> ItemDoc {
        let signature = format!("{}{}", visibility(public), trait_signature(name, methods));
        let members = methods.iter().map(|m| MemberDoc::new(m, None, None, doc.member(m))).collect();
        ItemDoc::bare(ItemKind::Trait, name, signature, doc, members)
    }

    pub fn to_page(&self) -> String {
        join(self.page_spans())
    }

    pub fn page_spans(&self) -> Vec<PageSpan> {
        let mut spans = Vec::new();
        push_lines(&mut spans, &self.source.clone().unwrap_or_else(|| self.signature.clone()), PagePart::Signature);
        if let Some(doc) = &self.doc {
            push_lines(&mut spans, &format!("\n\n{doc}"), PagePart::Description);
        }
        push_lines(&mut spans, &format!("\n\n{}", self.kind.member_heading()), PagePart::Heading);
        match (self.members.is_empty(), self.kind) {
            (true, _) => push_void(&mut spans),
            (false, ItemKind::Trait | ItemKind::Enum) => {
                push_table(&mut spans, self.members.iter().map(name_and_doc).collect())
            }
            (false, _) => push_table(&mut spans, self.members.iter().map(MemberDoc::cells).collect()),
        }
        if self.kind.hands_back() {
            push_lines(&mut spans, "\n\nReturns", PagePart::Heading);
            match &self.returns {
                None => push_void(&mut spans),
                Some(returned) => push_table(&mut spans, vec![returned.cells()]),
            }
        }
        if !self.locals.is_empty() {
            push_lines(&mut spans, "\n\nLocals", PagePart::Heading);
            push_table(&mut spans, self.locals.iter().map(MemberDoc::cells).collect());
        }
        if !self.functions.is_empty() {
            push_lines(&mut spans, "\n\nFunctions", PagePart::Heading);
            let rows = self
                .functions
                .iter()
                .map(|f| vec![(f.signature.clone(), PagePart::Code), (f.summary(), PagePart::MemberDoc)])
                .collect();
            push_table(&mut spans, rows);
        }
        if !self.implementors.is_empty() {
            push_lines(&mut spans, "\n\nImplemented by", PagePart::Heading);
            push_table(&mut spans, self.implementors.iter().map(|t| vec![(t.clone(), PagePart::Name)]).collect());
        }
        spans
    }

    fn markdown_sections(&self) -> String {
        let members = match self.kind {
            ItemKind::Trait | ItemKind::Enum => {
                self.members.iter().map(|m| bullet(&m.name, "", &m.doc_text())).collect()
            }
            _ => self.members.iter().map(MemberDoc::bullet).collect(),
        };
        let mut out = markdown_section(self.kind.member_heading(), members);
        if self.kind.hands_back() {
            out.push_str(&markdown_section("Returns", self.returns.iter().map(MemberDoc::bullet).collect()));
        }
        if !self.locals.is_empty() {
            out.push_str(&markdown_section("Locals", self.locals.iter().map(MemberDoc::bullet).collect()));
        }
        if !self.functions.is_empty() {
            let functions = self.functions.iter().map(|f| bullet(&f.signature, "", &f.summary())).collect();
            out.push_str(&markdown_section("Functions", functions));
        }
        if !self.implementors.is_empty() {
            let implementors = self.implementors.iter().map(|t| bullet(t, "", "")).collect();
            out.push_str(&markdown_section("Implemented by", implementors));
        }
        out
    }

    pub fn summary(&self) -> String {
        self.doc.as_deref().and_then(|d| d.lines().next()).unwrap_or("").to_string()
    }
}

pub fn implementations_page(method: &str, implementations: &[ItemDoc]) -> String {
    join(implementations_spans(method, implementations))
}

pub fn implementations_spans(method: &str, implementations: &[ItemDoc]) -> Vec<PageSpan> {
    let mut spans = Vec::new();
    push_lines(&mut spans, &format!("fn {method}"), PagePart::Signature);
    push_lines(&mut spans, "\n\nImplemented by", PagePart::Heading);
    let rows = implementations
        .iter()
        .map(|item| {
            let owner = item.name.split_once("::").map_or(item.name.as_str(), |(owner, _)| owner);
            vec![
                (owner.to_string(), PagePart::Name),
                (item.signature.clone(), PagePart::Code),
                (item.summary(), PagePart::MemberDoc),
            ]
        })
        .collect();
    push_table(&mut spans, rows);
    spans
}

fn self_type(param: &str, owner: Option<&str>) -> Option<String> {
    match (param, owner) {
        ("self", Some(owner)) => Some(owner.to_string()),
        _ => None,
    }
}

fn compiled_var(compiled: &[CompiledTypes], var: &str) -> Option<String> {
    either(compiled.iter().filter_map(|variant| variant.vars.get(var)))
}

fn compiled_return(compiled: &[CompiledTypes]) -> Option<String> {
    either(compiled.iter().map(|variant| &variant.returns))
}

fn either<'a>(words: impl Iterator<Item = &'a String>) -> Option<String> {
    let mut distinct: Vec<&str> = Vec::new();
    for word in words {
        if !distinct.contains(&word.as_str()) {
            distinct.push(word);
        }
    }
    (!distinct.is_empty()).then(|| distinct.join(" or "))
}

fn let_annotation(body: &[Stmt], name: &str) -> Option<String> {
    body.iter().find_map(|stmt| match stmt {
        Stmt::Let(bound, Some(written), _) | Stmt::Const(bound, Some(written), _) if bound == name => Some(written.clone()),
        Stmt::While(_, inner) | Stmt::ForLoop(_, _, inner) => let_annotation(inner, name),
        Stmt::IfElse(_, then, other) => {
            let_annotation(then, name).or_else(|| other.as_deref().and_then(|o| let_annotation(o, name)))
        }
        _ => None,
    })
}

fn nested_functions(body: &[Stmt]) -> Vec<ItemDoc> {
    body.iter()
        .filter_map(|stmt| match stmt {
            Stmt::FnDef { name, params, return_type, body, doc, public } => {
                let shape = FnShape { params, return_type: return_type.as_deref(), body, doc, public: *public, owner: None };
                Some(ItemDoc::function(ItemKind::Function, name, name, shape, &[]))
            }
            _ => None,
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PagePart {
    Signature,
    Description,
    Heading,
    Name,
    Type,
    MemberDoc,
    Code,
    Plain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSpan {
    pub part: PagePart,
    pub text: String,
}

fn join(spans: Vec<PageSpan>) -> String {
    spans.into_iter().map(|span| span.text).collect()
}

fn push_lines(spans: &mut Vec<PageSpan>, text: &str, part: PagePart) {
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            spans.push(PageSpan { part: PagePart::Plain, text: "\n".to_string() });
        }
        if !line.is_empty() {
            spans.push(PageSpan { part, text: line.to_string() });
        }
    }
}

fn push_void(spans: &mut Vec<PageSpan>) {
    spans.push(PageSpan { part: PagePart::Plain, text: "\n  ".to_string() });
    spans.push(PageSpan { part: PagePart::Type, text: "void".to_string() });
}

fn push_table(spans: &mut Vec<PageSpan>, rows: Vec<Vec<(String, PagePart)>>) {
    let mut widths = vec![0usize; rows.iter().map(Vec::len).max().unwrap_or(0)];
    for row in &rows {
        for (width, (cell, _)) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    for row in rows {
        let mut line = vec![PageSpan { part: PagePart::Plain, text: "\n ".to_string() }];
        for ((cell, part), width) in row.iter().zip(&widths) {
            if *width > 0 {
                line.push(PageSpan { part: *part, text: format!(" {cell:<width$} ") });
            }
        }
        trim_line_end(&mut line);
        spans.extend(line);
    }
}

fn trim_line_end(line: &mut Vec<PageSpan>) {
    while let Some(last) = line.last_mut() {
        let trimmed = last.text.trim_end();
        if trimmed.len() == last.text.len() {
            return;
        }
        last.text.truncate(trimmed.len());
        if !last.text.is_empty() {
            return;
        }
        line.pop();
    }
}

fn name_and_doc(member: &MemberDoc) -> Vec<(String, PagePart)> {
    vec![(member.name.clone(), PagePart::Name), (member.doc_text(), PagePart::MemberDoc)]
}

fn markdown_section(heading: &str, bullets: Vec<String>) -> String {
    let mut out = format!("\n**{heading}**\n\n");
    if bullets.is_empty() {
        out.push_str("- void\n");
    }
    for line in bullets {
        out.push_str(&format!("- {line}\n"));
    }
    out
}

fn bullet(name: &str, ty: &str, doc: &str) -> String {
    let head = match (name.is_empty(), ty.is_empty()) {
        (true, _) => ty.to_string(),
        (false, true) => format!("`{name}`"),
        (false, false) => format!("`{name}` {ty}"),
    };
    match doc.is_empty() {
        true => head,
        false => format!("{head}: {doc}"),
    }
}

impl ItemKind {
    pub fn member_heading(self) -> &'static str {
        match self {
            ItemKind::Function | ItemKind::Method => "Arguments",
            ItemKind::Struct => "Fields",
            ItemKind::Enum => "Variants",
            ItemKind::Trait => "Methods",
        }
    }

    fn hands_back(self) -> bool {
        matches!(self, ItemKind::Function | ItemKind::Method)
    }
}

impl MemberDoc {
    fn new(name: &str, ty: Option<String>, compiled: Option<String>, doc: Option<&str>) -> MemberDoc {
        MemberDoc {
            name: name.to_string(),
            compiled: match ty {
                Some(_) => None,
                None => compiled,
            },
            ty,
            doc: doc.map(str::to_string),
        }
    }

    pub fn type_text(&self) -> String {
        self.ty.clone().or_else(|| self.compiled.clone()).unwrap_or_else(|| "any".to_string())
    }

    pub fn doc_text(&self) -> String {
        self.doc.as_deref().map(|text| text.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default()
    }

    pub fn cells(&self) -> Vec<(String, PagePart)> {
        vec![
            (self.name.clone(), PagePart::Name),
            (self.type_text(), PagePart::Type),
            (self.doc_text(), PagePart::MemberDoc),
        ]
    }

    fn bullet(&self) -> String {
        bullet(&self.name, &self.type_text(), &self.doc_text())
    }
}

fn items_of(stmts: &[Stmt]) -> Vec<ItemDoc> {
    let mut items = Vec::new();
    let mut traits: Vec<(&str, &Doc)> = Vec::new();
    for stmt in stmts {
        match stmt {
            Stmt::FnDef { name, params, return_type, body, doc, public } => {
                let shape = FnShape { params, return_type: return_type.as_deref(), body, doc, public: *public, owner: None };
                items.push(ItemDoc::function(ItemKind::Function, name, name, shape, &[]));
            }
            Stmt::StructDef { name, fields, doc, public } => {
                items.push(ItemDoc::structure(name, fields, doc, *public));
            }
            Stmt::EnumDef { name, variants, doc, public } => {
                items.push(ItemDoc::variants(name, variants, doc, *public));
            }
            Stmt::TraitDef { name, methods, doc, public } => {
                traits.push((name, doc));
                let mut item = ItemDoc::trait_of(name, methods, doc, *public);
                item.implementors = implementors_in(stmts, name);
                items.push(item);
            }
            Stmt::ImplBlock { type_name, trait_name, methods } => {
                let trait_doc = traits.iter().rev().find(|(name, _)| Some(*name) == trait_name.as_deref()).map(|(_, doc)| *doc);
                for method in methods {
                    let Stmt::FnDef { name, params, return_type, body, doc, public } = method else { continue };
                    let doc = doc.inheriting(trait_doc, name);
                    let shape = FnShape {
                        params,
                        return_type: return_type.as_deref(),
                        body,
                        doc: &doc,
                        public: *public,
                        owner: Some(type_name),
                    };
                    let qualified = format!("{type_name}::{name}");
                    items.push(ItemDoc::function(ItemKind::Method, &qualified, name, shape, &[]));
                }
            }
            _ => {}
        }
    }
    items
}

fn implementors_in(stmts: &[Stmt], wanted: &str) -> Vec<String> {
    let mut types: Vec<String> = Vec::new();
    for stmt in stmts {
        if let Stmt::ImplBlock { type_name, trait_name: Some(trait_name), .. } = stmt
            && trait_name == wanted
            && !types.contains(type_name)
        {
            types.push(type_name.clone());
        }
    }
    types
}

pub(crate) fn members_of(members: &[(String, Option<String>)], doc: &Doc) -> Vec<MemberDoc> {
    members.iter().map(|(name, ty)| MemberDoc::new(name, ty.clone(), None, doc.member(name))).collect()
}

const SECTIONS: [(ItemKind, &str); 5] = [
    (ItemKind::Struct, "Structs"),
    (ItemKind::Enum, "Enums"),
    (ItemKind::Trait, "Traits"),
    (ItemKind::Function, "Functions"),
    (ItemKind::Method, "Methods"),
];

impl ModuleDoc {
    pub fn to_markdown(&self) -> String {
        let mut out = format!("# {}\n", self.name);
        if let Some(doc) = &self.doc {
            out.push_str(&format!("\n{doc}\n"));
        }
        for (kind, heading) in SECTIONS {
            let items: Vec<&ItemDoc> = self.items.iter().filter(|i| i.kind == kind).collect();
            if items.is_empty() {
                continue;
            }
            out.push_str(&format!("\n## {heading}\n"));
            for item in items {
                out.push_str(&format!("\n### {}\n\n```{}\n{}\n```\n", item.name, self.lang, item.signature));
                if let Some(doc) = &item.doc {
                    out.push_str(&format!("\n{doc}\n"));
                }
                out.push_str(&item.markdown_sections());
            }
        }
        out
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a module doc is strings, lists and options, which always serialise")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GEOMETRY: &str = concat!(
        "//! Geometry helpers.\n",
        "\n/// A point on the plane.\nStruct Point { x \\\\ across \\\\, y }\n",
        "trait Shape {\n    fn area(self)\n}\n",
        "\n/// Area of a rectangle.\nfn area(w \\\\ width \\\\, h: int) {\n    w * h\n}\n",
        "impl Point {\n    \n/// Distance from the origin.\n    fn len(self) {\n        sqrt(self.x ^ 2 + self.y ^ 2)\n    }\n}",
    );

    fn member(name: &str, ty: Option<&str>, doc: Option<&str>) -> MemberDoc {
        MemberDoc { name: name.into(), ty: ty.map(Into::into), compiled: None, doc: doc.map(Into::into) }
    }

    fn item(kind: ItemKind, name: &str, signature: &str, doc: Option<&str>, members: Vec<MemberDoc>) -> ItemDoc {
        ItemDoc {
            kind,
            name: name.into(),
            signature: signature.into(),
            source: None,
            doc: doc.map(Into::into),
            members,
            returns: None,
            locals: Vec::new(),
            functions: Vec::new(),
            implementors: Vec::new(),
        }
    }

    fn returning(mut item: ItemDoc, returned: MemberDoc) -> ItemDoc {
        item.returns = Some(returned);
        item
    }

    fn geometry() -> ModuleDoc {
        module_docs(&Interpreter::new(), "geometry", GEOMETRY).expect("the module parses")
    }

    #[test]
    fn a_page_gives_every_cell_the_part_it_plays() {
        let module = geometry();
        let item = named(&module, "area");
        let cells: Vec<(PagePart, String)> = item
            .page_spans()
            .into_iter()
            .filter(|span| !matches!(span.part, PagePart::Plain | PagePart::Signature))
            .map(|span| (span.part, span.text.trim().to_string()))
            .collect();
        assert_eq!(
            cells,
            vec![
                (PagePart::Description, "Area of a rectangle.".to_string()),
                (PagePart::Heading, "Arguments".to_string()),
                (PagePart::Name, "w".to_string()),
                (PagePart::Type, "any".to_string()),
                (PagePart::MemberDoc, "width".to_string()),
                (PagePart::Name, "h".to_string()),
                (PagePart::Type, "int".to_string()),
                (PagePart::Heading, "Returns".to_string()),
                (PagePart::Type, "any".to_string()),
            ],
        );
    }

    #[test]
    fn a_module_lists_every_definition_with_its_docs() {
        assert_eq!(
            geometry(),
            ModuleDoc {
                name: "geometry".into(),
                lang: "cordial".into(),
                doc: Some("Geometry helpers.".into()),
                items: vec![
                    item(
                        ItemKind::Struct,
                        "Point",
                        "Struct Point { x, y }",
                        Some("A point on the plane."),
                        vec![member("x", None, Some("across")), member("y", None, None)],
                    ),
                    item(ItemKind::Trait, "Shape", "trait Shape { fn area }", None, vec![member("area", None, None)]),
                    returning(
                        item(
                            ItemKind::Function,
                            "area",
                            "fn area(w, h: int) -> value",
                            Some("Area of a rectangle."),
                            vec![member("w", None, Some("width")), member("h", Some("int"), None)],
                        ),
                        member("", None, None),
                    ),
                    returning(
                        item(
                            ItemKind::Method,
                            "Point::len",
                            "fn len(self) -> value",
                            Some("Distance from the origin."),
                            vec![member("self", Some("Point"), None)],
                        ),
                        member("", None, None),
                    ),
                ],
            },
        );
    }

    const SHAPES: &str = concat!(
        "trait Shape {\n    /// Area enclosed.\n    fn area(self)\n}\n",
        "Struct Sq { side }\n",
        "impl Shape for Sq {\n    fn area(self) {\n        self.side * self.side\n    }\n}\n",
        "impl Sq {\n    fn grow(self) {\n        self.side + 1\n    }\n}\n",
    );

    fn shapes() -> ModuleDoc {
        module_docs(&Interpreter::new(), "shapes", SHAPES).expect("the module parses")
    }

    fn named<'a>(module: &'a ModuleDoc, name: &str) -> &'a ItemDoc {
        module.items.iter().find(|i| i.name == name).expect("the module defines the item")
    }

    #[test]
    fn a_trait_lists_the_types_implementing_it() {
        assert_eq!(named(&shapes(), "Shape").implementors, vec!["Sq".to_string()]);
    }

    #[test]
    fn an_inherent_impl_implements_no_trait() {
        let source = SHAPES.replace("impl Shape for Sq", "impl Sq");
        let module = module_docs(&Interpreter::new(), "shapes", &source).expect("the module parses");
        assert_eq!(named(&module, "Shape").implementors, Vec::<String>::new());
    }

    #[test]
    fn an_undocumented_trait_method_takes_the_traits_doc() {
        assert_eq!(named(&shapes(), "Sq::area").doc.as_deref(), Some("Area enclosed."));
    }

    #[test]
    fn a_method_of_the_same_name_outside_the_trait_impl_takes_nothing() {
        let source = SHAPES.replace("impl Shape for Sq", "impl Sq");
        let module = module_docs(&Interpreter::new(), "shapes", &source).expect("the module parses");
        assert_eq!(named(&module, "Sq::area").doc, None);
    }

    #[test]
    fn a_module_without_an_inner_doc_has_none() {
        let docs = module_docs(&Interpreter::new(), "bare", "fn f(x) {\n    x\n}").expect("the module parses");
        assert_eq!(docs.doc, None);
    }

    #[test]
    fn documenting_runs_nothing() {
        let source = "fn f(x) {\n    x\n}\nnot_defined_anywhere()";
        let docs = module_docs(&Interpreter::new(), "m", source).expect("parsing alone succeeds");
        assert_eq!(docs.items.len(), 1);
        assert_eq!(
            Interpreter::new().exec(source).map(|_| ()).map_err(|d| d.to_string()),
            Err("undefined function 'not_defined_anywhere'".to_string()),
        );
    }

    #[test]
    fn a_note_is_documented_from_its_code_lines_only() {
        let text = "# Notes\nSome prose about doubling.\n/// Doubles x.\nfn d(x) {\n    x * 2\n}\n/= d(2)";
        let docs = note_docs(&Interpreter::new(), "notes", text).expect("the note's code parses");
        let names: Vec<&str> = docs.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["d"]);
        assert_eq!(docs.items[0].doc.as_deref(), Some("Doubles x."));
    }

    #[test]
    fn markdown_lists_each_items_members_under_it() {
        assert_eq!(
            geometry().to_markdown(),
            "# geometry\n\
\n\
Geometry helpers.\n\
\n\
## Structs\n\
\n\
### Point\n\
\n\
```cordial\n\
Struct Point { x, y }\n\
```\n\
\n\
A point on the plane.\n\
\n\
**Fields**\n\
\n\
- `x` any: across\n\
- `y` any\n\
\n\
## Traits\n\
\n\
### Shape\n\
\n\
```cordial\n\
trait Shape { fn area }\n\
```\n\
\n\
**Methods**\n\
\n\
- `area`\n\
\n\
## Functions\n\
\n\
### area\n\
\n\
```cordial\n\
fn area(w, h: int) -> value\n\
```\n\
\n\
Area of a rectangle.\n\
\n\
**Arguments**\n\
\n\
- `w` any: width\n\
- `h` int\n\
\n\
**Returns**\n\
\n\
- any\n\
\n\
## Methods\n\
\n\
### Point::len\n\
\n\
```cordial\n\
fn len(self) -> value\n\
```\n\
\n\
Distance from the origin.\n\
\n\
**Arguments**\n\
\n\
- `self` Point\n\
\n\
**Returns**\n\
\n\
- any\n",
        );
    }

    #[test]
    fn markdown_lists_locals_inner_functions_and_implementors() {
        let source = concat!(
            "trait Shape {\n    fn area(self)\n}\n",
            "impl Shape for Sq {\n    fn area(self) {\n        self.side * self.side\n    }\n}\n",
            "fn outer(n) {\n    /// Squares y.\n    fn inner(y) {\n        y * y\n    }\n",
            "    let kept = n \\\\ as given \\\\\n    inner(kept)\n}\n",
        );
        let module = module_docs(&Interpreter::new(), "m", source).expect("the module parses");
        let sections: Vec<String> = module.items.iter().map(ItemDoc::markdown_sections).collect();
        assert_eq!(
            sections,
            vec![
                "\n**Methods**\n\n- `area`\n\n**Implemented by**\n\n- `Sq`\n".to_string(),
                "\n**Arguments**\n\n- `self` Sq\n\n**Returns**\n\n- any\n".to_string(),
                concat!(
                    "\n**Arguments**\n\n- `n` any\n\n**Returns**\n\n- any\n",
                    "\n**Locals**\n\n- `kept` any: as given\n",
                    "\n**Functions**\n\n- `fn inner(y) -> value`: Squares y.\n",
                )
                .to_string(),
            ],
        );
    }

    #[test]
    fn markdown_leaves_out_what_a_module_does_not_have() {
        let source = "trait Shape {\n    fn area(self)\n}\nfn outer(n) {\n    let kept = n\n    kept\n}\n";
        let module = module_docs(&Interpreter::new(), "m", source).expect("the module parses");
        let sections: Vec<String> = module.items.iter().map(ItemDoc::markdown_sections).collect();
        assert_eq!(
            sections,
            vec![
                "\n**Methods**\n\n- `area`\n".to_string(),
                "\n**Arguments**\n\n- `n` any\n\n**Returns**\n\n- `kept` any\n".to_string(),
            ],
        );
    }

    #[test]
    fn markdown_leaves_out_empty_sections() {
        let docs = module_docs(&Interpreter::new(), "m", "//! Just a note.\nlet x = 1").expect("the module parses");
        assert_eq!(docs.to_markdown(), "# m\n\nJust a note.\n");
    }

    #[test]
    fn json_carries_the_same_model() {
        let docs = module_docs(&Interpreter::new(), "m", "fn f(n \\\\ count \\\\) {\n    n * 2\n}").expect("the module parses");
        assert_eq!(
            docs.to_json(),
            "{\n  \"name\": \"m\",\n  \"lang\": \"cordial\",\n  \"doc\": null,\n  \"items\": [\n    {\n      \"kind\": \"function\",\n      \"name\": \"f\",\n      \"signature\": \"fn f(n) -> value\",\n      \"doc\": null,\n      \"members\": [\n        {\n          \"name\": \"n\",\n          \"ty\": null,\n          \"doc\": \"count\"\n        }\n      ],\n      \"returns\": {\n        \"name\": \"\",\n        \"ty\": null,\n        \"doc\": null\n      }\n    }\n  ]\n}",
        );
    }
}
