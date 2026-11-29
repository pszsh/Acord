use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use quote::ToTokens;
use syn::visit::Visit;

use crate::test_file::{Block, Entry, TestFile};

pub const MODULE: &str = "__sapling";
pub const ABI_MODULE: &str = "__sapling_abi";

pub struct Reached {
    pub source: PathBuf,
    pub module: String,
    pub symbols: BTreeMap<String, String>,
    pub paths: BTreeMap<String, Vec<String>>,
    pub stands_for: BTreeMap<String, Vec<Program>>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Program {
    pub file: PathBuf,
    pub owner: Option<String>,
    pub name: String,
}

pub struct Place {
    pub source: PathBuf,
    pub crate_root: PathBuf,
    pub crate_name: String,
    pub module: Vec<String>,
}

impl Place {
    pub fn of(source: &Path) -> Result<Place, String> {
        let crate_root = crate::paths::crate_root(source)?;
        let package = crate::sandbox::package_name(&crate_root)?;
        let module = crate::sandbox::module_of(&crate_root, &source.display().to_string())
            .ok_or_else(|| format!("{} sits outside its crate's src", source.display()))?;
        let module = module.split("::").filter(|m| !m.is_empty()).map(str::to_string).collect();
        Ok(Place { source: source.to_path_buf(), crate_root, crate_name: package.replace('-', "_"), module })
    }

    fn file_for(&self, module: &[String]) -> Option<PathBuf> {
        let src = self.crate_root.join("src");
        if module.is_empty() {
            return ["lib.rs", "main.rs"].iter().map(|f| src.join(f)).find(|p| p.is_file());
        }
        let joined: PathBuf = module.iter().collect();
        [src.join(&joined).with_extension("rs"), src.join(&joined).join("mod.rs")].into_iter().find(|p| p.is_file())
    }
}

pub fn called(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut at = 0;
    let mut previous_word = String::new();
    let mut previous_mark = ' ';
    while at < chars.len() {
        let c = chars[at];
        if c == '"' {
            at += 1;
            while at < chars.len() && chars[at] != '"' {
                at += if chars[at] == '\\' { 2 } else { 1 };
            }
            at += 1;
            previous_mark = '"';
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let start = at;
            while at < chars.len() && (chars[at].is_alphanumeric() || chars[at] == '_' || (chars[at] == ':' && chars.get(at + 1) == Some(&':'))) {
                at += if chars[at] == ':' { 2 } else { 1 };
            }
            let mut path: String = chars[start..at].iter().collect();
            if path.ends_with("::") && chars.get(at) == Some(&'<') {
                let opened = at;
                let mut depth = 0i32;
                while at < chars.len() {
                    match chars[at] {
                        '<' => depth += 1,
                        '>' => depth -= 1,
                        _ => {}
                    }
                    at += 1;
                    if depth == 0 {
                        break;
                    }
                }
                path.push_str(&chars[opened..at].iter().collect::<String>());
            }
            let mut next = at;
            while next < chars.len() && chars[next] == ' ' {
                next += 1;
            }
            let is_call = chars.get(next) == Some(&'(');
            let after_dot = previous_mark == '.';
            let defining = previous_word == "fn";
            if is_call && !after_dot && !defining && !KEYWORDS.contains(&path.as_str()) {
                out.push(path.clone());
            }
            previous_word = path;
            previous_mark = 'a';
            continue;
        }
        if !c.is_whitespace() {
            previous_mark = c;
            previous_word.clear();
        }
        at += 1;
    }
    out
}

const KEYWORDS: &[&str] = &["if", "while", "for", "match", "return", "fn", "let", "in", "and", "or", "not", "Some", "Ok", "Err"];

fn defined(text: &str) -> Vec<String> {
    let words: Vec<&str> = text.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    words.windows(2).filter(|w| matches!(w[0], "fn" | "let" | "const")).map(|w| w[1].to_string()).collect()
}

fn cordial_texts(file: &TestFile) -> Vec<String> {
    fn of_block(block: &Block, out: &mut Vec<String>) {
        for entry in &block.body {
            match entry {
                Entry::Statement(s) => out.push(s.text.clone()),
                Entry::Check(c) => {
                    out.push(c.expr.clone());
                    out.extend(c.when.iter().map(|w| w.strip_prefix("Err(").and_then(|w| w.strip_suffix(')')).unwrap_or(w).to_string()));
                }
                Entry::Block(inner) => of_block(inner, out),
            }
        }
    }
    let mut out: Vec<String> = file.preamble.iter().map(|s| s.text.clone()).collect();
    for block in &file.blocks {
        of_block(block, &mut out);
    }
    out
}

pub fn aliases(file: &TestFile) -> BTreeMap<String, String> {
    fn of_block(block: &Block, out: &mut BTreeMap<String, String>) {
        for (alias, target) in block.aliases.iter().zip(&block.targets) {
            out.insert(alias.clone(), target.clone());
        }
        for entry in &block.body {
            if let Entry::Block(inner) = entry {
                of_block(inner, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    for block in &file.blocks {
        of_block(block, &mut out);
    }
    out
}

pub fn targets(file: &TestFile) -> Vec<(usize, String)> {
    fn of_block(block: &Block, out: &mut Vec<(usize, String)>) {
        out.extend(block.targets.iter().map(|t| (block.line, t.clone())));
        for entry in &block.body {
            if let Entry::Block(inner) = entry {
                of_block(inner, out);
            }
        }
    }
    let mut out = Vec::new();
    for block in &file.blocks {
        of_block(block, &mut out);
    }
    out
}

struct Found {
    call: String,
    signature: syn::Signature,
    self_type: Option<String>,
    impl_params: Vec<String>,
    others: Vec<String>,
    fn_args: Vec<String>,
    owner_args: Vec<String>,
    named: String,
    file: Option<PathBuf>,
    body: Option<syn::Block>,
}

impl Found {
    fn plain(call: String, signature: syn::Signature) -> Found {
        Found {
            named: call.clone(),
            call,
            signature,
            self_type: None,
            impl_params: Vec::new(),
            others: Vec::new(),
            fn_args: Vec::new(),
            owner_args: Vec::new(),
            file: None,
            body: None,
        }
    }

    fn in_file(self, file: &Path) -> Found {
        Found { file: Some(file.to_path_buf()), ..self }
    }

    fn program(&self) -> Option<Program> {
        Some(Program { file: self.file.clone()?, owner: self.self_type.clone(), name: self.signature.ident.to_string() })
    }
}

fn programs_of(found: &Found, place: &Place, source: &syn::File, helpers: &syn::File, depth: usize) -> Vec<Program> {
    if let Some(program) = found.program() {
        return vec![program];
    }
    let Some(body) = &found.body else { return Vec::new() };
    if depth == 0 {
        return Vec::new();
    }
    let mut paths = Vec::new();
    PathCalls(&mut paths).visit_block(body);
    let mut out: Vec<Program> = paths
        .iter()
        .filter_map(|path| find(path, place, source, helpers))
        .flat_map(|inner| programs_of(&inner, place, source, helpers, depth - 1))
        .collect();
    out.sort();
    out.dedup();
    out
}

struct PathCalls<'a>(&'a mut Vec<String>);

impl<'ast> syn::visit::Visit<'ast> for PathCalls<'_> {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = &*call.func {
            self.0.push(path.path.to_token_stream().to_string().replace(' ', ""));
        }
        syn::visit::visit_expr_call(self, call);
    }
}


struct Turbofished {
    bare: String,
    fn_args: Vec<String>,
    owner_args: Vec<String>,
}

fn turbofished(target: &str) -> Turbofished {
    let mut kept: Vec<String> = Vec::new();
    let mut lists: Vec<Option<Vec<String>>> = Vec::new();
    for part in split_path(target) {
        let typed = part.starts_with('<') && !part.contains(" as ");
        match (typed, lists.last_mut()) {
            (true, Some(slot)) => *slot = Some(type_list(&part[1..part.len().saturating_sub(1)])),
            _ => {
                kept.push(part);
                lists.push(None);
            }
        }
    }
    let n = lists.len();
    let fn_args = lists.last().cloned().flatten().unwrap_or_default();
    let owner_args = n.checked_sub(2).and_then(|at| lists[at].clone()).unwrap_or_default();
    Turbofished { bare: kept.join("::"), fn_args, owner_args }
}

fn type_list(list: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    for c in list.chars() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut current).trim().to_string());
                continue;
            }
            _ => {}
        }
        current.push(c);
    }
    let last = current.trim().to_string();
    if !last.is_empty() {
        out.push(last);
    }
    out
}

fn turbofish(args: &[String]) -> String {
    match args.is_empty() {
        true => String::new(),
        false => format!("::<{}>", args.join(", ")),
    }
}

fn located(target: &str, place: &Place, source: &syn::File, helpers: &syn::File) -> Result<Option<Found>, String> {
    let typed = turbofished(target);
    let Some(mut found) = find(&typed.bare, place, source, helpers) else { return Ok(None) };
    if !found.others.is_empty() {
        return Err(format!("`{target}` could be any of {}; name one", found.others.join(", ")));
    }
    found.named = found.call.clone();
    if !typed.owner_args.is_empty() {
        let (owner, name) = found.call.rsplit_once("::").map(|(o, n)| (o.to_string(), n.to_string())).unwrap_or_default();
        found.call = format!("{}{}::{name}", without_parameters(&owner), turbofish(&typed.owner_args));
    }
    found.call.push_str(&turbofish(&typed.fn_args));
    found.fn_args = typed.fn_args;
    found.owner_args = typed.owner_args;
    Ok(Some(found))
}

pub fn reach(file: &TestFile, place: &Place) -> Result<Reached, String> {
    let source_text = std::fs::read_to_string(&place.source).map_err(|e| format!("{}: {e}", place.source.display()))?;
    let source = syn::parse_file(&source_text).map_err(|e| format!("{}: {e}", place.source.display()))?;
    let helpers_text: String = file.rust.iter().map(|f| f.text.as_str()).collect::<Vec<_>>().join("\n");
    let helpers = syn::parse_file(&helpers_text).map_err(|e| format!("{}: a ```rust block does not parse: {e}", file.path.display()))?;

    for (line, target) in targets(file) {
        if located(target.as_str(), place, &source, &helpers).map_err(|why| format!("{}:{line}: {why}", file.path.display()))?.is_none() {
            return Err(format!("{}:{line}: `{target}` names no function {} can see", file.path.display(), place.source.display()));
        }
    }

    let aliases = aliases(file);
    let texts = cordial_texts(file);
    let defined: BTreeSet<String> = texts.iter().flat_map(|t| defined(t)).collect();
    let mut wanted: BTreeSet<String> = BTreeSet::new();
    for text in &texts {
        for name in called(text) {
            let bare = !name.contains("::");
            if bare && (defined.contains(&name) || acord_core::interp::builtin_claims(&name)) && !aliases.contains_key(&name) {
                continue;
            }
            wanted.insert(name);
        }
    }

    let mut wrappers = String::new();
    let mut symbols = BTreeMap::new();
    let mut paths = BTreeMap::new();
    for name in wanted {
        let target = aliases.get(&name).cloned().unwrap_or_else(|| name.clone());
        let found = located(&target, place, &source, &helpers)
            .map_err(|why| format!("{}: {why}", file.path.display()))?
            .ok_or_else(|| format!("{}: `{name}` is no function {} can see", file.path.display(), place.source.display()))?;
        let symbol = symbol_for(place, &name);
        wrappers.push_str(&wrapper(&symbol, &found).map_err(|why| format!("{}: `{name}`: {why}", file.path.display()))?);
        paths.insert(name.clone(), crate_path_for(place, &name));
        symbols.insert(name, symbol);
    }

    let module = format!(
        "\n#[doc(hidden)]\n#[allow(dead_code, unused_imports, unused_variables, unused_parens, clippy::all)]\npub mod {MODULE} {{\n    use super::*;\n    use crate::{ABI_MODULE}::*;\n{helpers_text}\n{wrappers}}}\n"
    );
    let mut stands_for = BTreeMap::new();
    let named: BTreeSet<String> = aliases.keys().cloned().chain(targets(file).into_iter().map(|(_, t)| t)).chain(texts.iter().flat_map(|t| called(t))).collect();
    for name in named {
        let target = aliases.get(&name).cloned().unwrap_or_else(|| name.clone());
        if let Ok(Some(found)) = located(&target, place, &source, &helpers) {
            stands_for.insert(name, programs_of(&found, place, &source, &helpers, 4));
        }
    }
    Ok(Reached { source: place.source.clone(), module, symbols, paths, stands_for })
}

pub fn crate_path_for(place: &Place, name: &str) -> Vec<String> {
    let mut path = vec!["sapling".to_string(), place.crate_name.clone()];
    path.extend(place.module.iter().cloned());
    path.push(name.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect());
    path
}

fn symbol_for(place: &Place, name: &str) -> String {
    acord_compile::crate_shim::mangle(&crate_path_for(place, name))
}

fn tag_of(shape: &Shape) -> u16 {
    use acord_compile::crate_shim::{TAG_REF, TAG_SEQ};
    let seq = |inner: &Shape| TAG_SEQ | ((tag_of(inner) & 0xff) << 8);
    match shape {
        Shape::Nothing => 6,
        Shape::Number(_) | Shape::Whole(_) => 1,
        Shape::Truth => 2,
        Shape::Text => 3,
        Shape::TextRef => 3 | TAG_REF,
        Shape::List(inner) | Shape::Maybe(inner) => seq(inner),
        Shape::ListRef(inner) => seq(inner) | TAG_REF,
        Shape::TextListRef => seq(&Shape::Text) | TAG_REF,
        Shape::Object(_) => 4,
        Shape::ObjectRef(_) => 4 | TAG_REF,
    }
}

fn returned_tag(output: &syn::ReturnType, self_type: Option<&str>) -> Result<u16, String> {
    let syn::ReturnType::Type(_, ty) = output else { return Ok(6) };
    if let syn::Type::Path(p) = &**ty
        && last_ident(p) == "Result"
    {
        return Ok(tag_of(&shape(&only_argument(p)?, self_type)?) | acord_compile::crate_shim::TAG_FALLIBLE);
    }
    Ok(tag_of(&shape(ty, self_type)?))
}

fn find(target: &str, place: &Place, source: &syn::File, helpers: &syn::File) -> Option<Found> {
    let segments = split_path(target);
    let (last, owner) = segments.split_last()?;
    if owner.is_empty() {
        return in_items(&helpers.items, last, None)
            .or_else(|| in_items(&source.items, last, None).map(|found| found.in_file(&place.source)))
            .or_else(|| imported(last, place, source));
    }
    let owner_text = owner.join("::");
    if let Some(found) = in_items(&source.items, last, Some(&owner_text)) {
        return Some(found.in_file(&place.source));
    }
    if let Some(found) = in_any_file(place, last, &owner_text) {
        return Some(found);
    }
    let (module, rest) = absolute_module(owner, place);
    let file = place.file_for(&module)?;
    let text = std::fs::read_to_string(&file).ok()?;
    let parsed = syn::parse_file(&text).ok()?;
    let owner = (!rest.is_empty()).then(|| rest.join("::"));
    let mut found = in_items(&parsed.items, last, owner.as_deref())?.in_file(&file);
    found.call = target.to_string();
    Some(found)
}

fn in_any_file(place: &Place, name: &str, owner: &str) -> Option<Found> {
    let mut stack = vec![place.crate_root.join("src")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            if !text.contains(name) {
                continue;
            }
            let Ok(parsed) = syn::parse_file(&text) else { continue };
            if let Some(found) = in_items(&parsed.items, name, Some(owner)) {
                return Some(found.in_file(&path));
            }
        }
    }
    None
}

fn split_path(target: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    let chars: Vec<char> = target.chars().collect();
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            ':' if depth == 0 && chars.get(at + 1) == Some(&':') => {
                parts.push(std::mem::take(&mut current).trim().to_string());
                at += 2;
                continue;
            }
            _ => {}
        }
        current.push(c);
        at += 1;
    }
    parts.push(current.trim().to_string());
    parts
}

fn absolute_module(owner: &[String], place: &Place) -> (Vec<String>, Vec<String>) {
    let mut module: Vec<String> = match owner.first().map(String::as_str) {
        Some("crate") => Vec::new(),
        Some("super") => place.module[..place.module.len().saturating_sub(1)].to_vec(),
        Some("self") => place.module.clone(),
        _ => place.module.clone(),
    };
    let rest: Vec<String> = owner.iter().skip_while(|s| matches!(s.as_str(), "crate" | "super" | "self")).cloned().collect();
    let mut taken = 0;
    for segment in &rest {
        let mut deeper = module.clone();
        deeper.push(segment.clone());
        if place.file_for(&deeper).is_none() {
            break;
        }
        module = deeper;
        taken += 1;
    }
    (module, rest[taken..].to_vec())
}

fn imported(name: &str, place: &Place, source: &syn::File) -> Option<Found> {
    for item in &source.items {
        let syn::Item::Use(used) = item else { continue };
        let mut paths = Vec::new();
        flatten_use(&used.tree, Vec::new(), &mut paths);
        for (path, bound) in paths {
            if bound != name || path.first().map(String::as_str) != Some("crate") {
                continue;
            }
            let mut found = find(&path.join("::"), place, source, &syn::File { shebang: None, attrs: Vec::new(), items: Vec::new() })?;
            found.call = name.to_string();
            return Some(found);
        }
    }
    None
}

fn flatten_use(tree: &syn::UseTree, prefix: Vec<String>, out: &mut Vec<(Vec<String>, String)>) {
    match tree {
        syn::UseTree::Path(p) => {
            let mut next = prefix;
            next.push(p.ident.to_string());
            flatten_use(&p.tree, next, out);
        }
        syn::UseTree::Name(n) => {
            let mut path = prefix;
            path.push(n.ident.to_string());
            out.push((path, n.ident.to_string()));
        }
        syn::UseTree::Rename(r) => {
            let mut path = prefix;
            path.push(r.ident.to_string());
            out.push((path, r.rename.to_string()));
        }
        syn::UseTree::Group(g) => {
            for inner in &g.items {
                flatten_use(inner, prefix.clone(), out);
            }
        }
        syn::UseTree::Glob(_) => {}
    }
}

fn in_items(items: &[syn::Item], name: &str, owner: Option<&str>) -> Option<Found> {
    let mut matched: Vec<Found> = Vec::new();
    for item in items {
        match (item, owner) {
            (syn::Item::Fn(f), None) if f.sig.ident == name => {
                return Some(Found { body: Some((*f.block).clone()), ..Found::plain(name.to_string(), f.sig.clone()) });
            }
            (syn::Item::Impl(imp), Some(owner)) => {
                let self_type = imp.self_ty.to_token_stream().to_string().replace(' ', "");
                let bare_self = without_parameters(&self_type);
                let trait_name = imp.trait_.as_ref().and_then(|(_, path, _)| path.segments.last()).map(|s| s.ident.to_string());
                let asked = owner.replace(' ', "");
                let named = match &trait_name {
                    Some(t) => asked == format!("<{bare_self}as{t}>") || asked == format!("<{self_type}as{t}>") || without_parameters(&asked) == bare_self,
                    None => without_parameters(&asked) == bare_self,
                };
                if !named {
                    continue;
                }
                for inner in &imp.items {
                    if let syn::ImplItem::Fn(f) = inner
                        && f.sig.ident == name
                    {
                        let call = match &imp.trait_ {
                            Some((_, path, _)) => format!("<{self_type} as {}>::{name}", path.to_token_stream().to_string().replace(' ', "")),
                            None => format!("{bare_self}::{name}"),
                        };
                        let impl_params = imp.generics.type_params().map(|p| p.ident.to_string()).collect();
                        matched.push(Found { self_type: Some(self_type.clone()), impl_params, ..Found::plain(call, f.sig.clone()) });
                    }
                }
            }
            _ => {}
        }
    }
    let mut found = matched.into_iter();
    let first = found.next()?;
    let others: Vec<String> = found.map(|f| format!("`{}`", f.call)).collect();
    match others.is_empty() {
        true => Some(first),
        false => Some(Found { others: std::iter::once(format!("`{}`", first.call)).chain(others).collect(), ..first }),
    }
}

fn without_parameters(path: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in path.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

enum Shape {
    Nothing,
    Number(String),
    Whole(String),
    Truth,
    Text,
    TextRef,
    List(Box<Shape>),
    ListRef(Box<Shape>),
    TextListRef,
    Maybe(Box<Shape>),
    Object(String),
    ObjectRef(String),
}

fn shape(ty: &syn::Type, self_type: Option<&str>) -> Result<Shape, String> {
    let written = |t: &syn::Type| {
        let text = t.to_token_stream().to_string();
        match self_type {
            Some(own) => text.replace("Self", own),
            None => text,
        }
    };
    match ty {
        syn::Type::Reference(r) if r.mutability.is_some() => Err(format!("takes `{}`, and a test cannot lend out something to change", written(ty))),
        syn::Type::Reference(r) => match &*r.elem {
            syn::Type::Path(p) if p.path.is_ident("str") => Ok(Shape::TextRef),
            syn::Type::Path(p) if p.path.is_ident("String") => Ok(Shape::TextRef),
            syn::Type::Slice(s) => match &*s.elem {
                syn::Type::Reference(inner) if matches!(&*inner.elem, syn::Type::Path(p) if p.path.is_ident("str")) => Ok(Shape::TextListRef),
                elem => Ok(Shape::ListRef(Box::new(shape(elem, self_type)?))),
            },
            syn::Type::Path(p) if last_ident(p) == "Vec" => Ok(Shape::ListRef(Box::new(shape(&only_argument(p)?, self_type)?))),
            elem => Ok(Shape::ObjectRef(written(elem))),
        },
        syn::Type::Path(p) => {
            let last = last_ident(p);
            match last.as_str() {
                "f64" | "f32" => Ok(Shape::Number(last)),
                "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64" | "u128" | "usize" => Ok(Shape::Whole(last)),
                "bool" => Ok(Shape::Truth),
                "String" => Ok(Shape::Text),
                "Vec" => Ok(Shape::List(Box::new(shape(&only_argument(p)?, self_type)?))),
                "Option" => Ok(Shape::Maybe(Box::new(shape(&only_argument(p)?, self_type)?))),
                _ => Ok(Shape::Object(written(ty))),
            }
        }
        syn::Type::Tuple(t) if t.elems.is_empty() => Ok(Shape::Nothing),
        syn::Type::ImplTrait(_) => Err(format!("takes `{}`, and a test can only pass a type it can name", written(ty))),
        other => Ok(Shape::Object(written(other))),
    }
}

fn last_ident(p: &syn::TypePath) -> String {
    p.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default()
}

fn only_argument(p: &syn::TypePath) -> Result<syn::Type, String> {
    match p.path.segments.last().map(|s| &s.arguments) {
        Some(syn::PathArguments::AngleBracketed(a)) => a
            .args
            .iter()
            .find_map(|arg| match arg {
                syn::GenericArgument::Type(t) => Some(t.clone()),
                _ => None,
            })
            .ok_or_else(|| format!("`{}` names no type inside it", p.to_token_stream())),
        _ => Err(format!("`{}` names no type inside it", p.to_token_stream())),
    }
}

fn owned(shape: &Shape, cell: &str) -> String {
    match shape {
        Shape::Nothing => "()".to_string(),
        Shape::Number(t) => format!("(sapling_number({cell})? as {t})"),
        Shape::Whole(t) => format!("sapling_whole::<{t}>({cell})?"),
        Shape::Truth => format!("sapling_truth({cell})?"),
        Shape::Text | Shape::TextRef => format!("sapling_text({cell})?"),
        Shape::List(inner) | Shape::ListRef(inner) => {
            format!("sapling_items({cell})?.iter().map(|item| Ok::<_, String>({})).collect::<Result<Vec<_>, String>>()?", owned(inner, "item"))
        }
        Shape::TextListRef => format!("sapling_items({cell})?.iter().map(sapling_text).collect::<Result<Vec<String>, String>>()?"),
        Shape::Maybe(inner) => format!("match sapling_items({cell})?.first() {{ Some(item) => Some({}), None => None }}", owned(inner, "item")),
        Shape::Object(t) => format!("acord_obj_cloned::<{t}>({cell})"),
        Shape::ObjectRef(t) => format!("acord_obj_ref::<{t}>(&acord_obj_held({cell})).clone()"),
    }
}

fn staged(shape: &Shape, i: usize) -> (String, String) {
    let cell = format!("&s[{i}]");
    match shape {
        Shape::TextRef => (format!("        let a{i} = {};\n", owned(shape, &cell)), format!("&a{i}")),
        Shape::ListRef(_) => (format!("        let a{i} = {};\n", owned(shape, &cell)), format!("&a{i}")),
        Shape::TextListRef => (
            format!("        let a{i} = {};\n        let b{i}: Vec<&str> = a{i}.iter().map(String::as_str).collect();\n", owned(shape, &cell)),
            format!("&b{i}"),
        ),
        Shape::ObjectRef(t) => (format!("        let h{i} = acord_obj_held({cell});\n"), format!("acord_obj_ref::<{t}>(&h{i})")),
        _ => (format!("        let a{i} = {};\n", owned(shape, &cell)), format!("a{i}")),
    }
}

fn returned(output: &syn::ReturnType, self_type: Option<&str>) -> Result<String, String> {
    let syn::ReturnType::Type(_, ty) = output else {
        return Ok("        let _ = r;\n        Ok(Abi::unit())\n".to_string());
    };
    if let syn::Type::Path(p) = &**ty
        && last_ident(p) == "Result"
    {
        let error = match p.path.segments.last().map(|s| &s.arguments) {
            Some(syn::PathArguments::AngleBracketed(a)) => a.args.iter().filter_map(|arg| match arg {
                syn::GenericArgument::Type(t) => Some(t.to_token_stream().to_string().replace(' ', "")),
                _ => None,
            }).nth(1),
            _ => None,
        };
        let told = match error.as_deref() {
            Some("String") | Some("&str") | Some("&'staticstr") => "e.to_string()",
            _ => "format!(\"{e:?}\")",
        };
        let ok = only_argument(p)?;
        return Ok(format!(
            "        match r {{\n            Ok(v) => Ok({}),\n            Err(e) => Err({told}),\n        }}\n",
            given(&ok, self_type)?
        ));
    }
    Ok(format!("        let v = r;\n        Ok({})\n", given(ty, self_type)?))
}

fn flat_passable(shape: &Shape) -> bool {
    matches!(shape, Shape::Number(_) | Shape::Whole(_) | Shape::Truth | Shape::Text | Shape::TextRef | Shape::Object(_) | Shape::ObjectRef(_))
}

fn flat_argument(shape: &Shape) -> bool {
    match shape {
        Shape::List(inner) | Shape::ListRef(inner) => matches!(**inner, Shape::Number(_) | Shape::Whole(_)),
        other => flat_passable(other),
    }
}

fn returned_shape(output: &syn::ReturnType, self_type: Option<&str>) -> Result<Shape, String> {
    let syn::ReturnType::Type(_, ty) = output else { return Ok(Shape::Nothing) };
    if let syn::Type::Path(p) = &**ty
        && last_ident(p) == "Result"
    {
        return shape(&only_argument(p)?, self_type);
    }
    shape(ty, self_type)
}

fn returns_flat(output: &syn::ReturnType, self_type: Option<&str>) -> Result<bool, String> {
    Ok(flat_argument(&returned_shape(output, self_type)?))
}

fn flat_entry(symbol: &str, shapes: &[Shape], invoked: &str, output: &syn::ReturnType, self_type: Option<&str>) -> Result<String, String> {
    let mut params = Vec::new();
    let mut taken = String::new();
    for (i, shape) in shapes.iter().enumerate() {
        match shape {
            Shape::Text | Shape::TextRef => {
                params.push(format!("p{i}: *const u8, n{i}: usize"));
                let owned = if matches!(shape, Shape::Text) { ".to_string()" } else { "" };
                taken.push_str(&format!("        let a{i} = sapling_text_of(p{i}, n{i})?{owned};\n"));
            }
            Shape::Object(t) => {
                params.push(format!("o{i}: i64"));
                taken.push_str(&format!("        let a{i} = acord_obj_ref::<{t}>(&acord_obj_at(o{i} as u64)).clone();\n"));
            }
            Shape::ObjectRef(_) => {
                params.push(format!("o{i}: i64"));
                taken.push_str(&format!("        let h{i} = acord_obj_at(o{i} as u64);\n"));
            }
            Shape::List(inner) | Shape::ListRef(inner) => {
                params.push(format!("p{i}: *const f64, n{i}: usize"));
                let each = match &**inner {
                    Shape::Whole(t) => format!("sapling_whole_of::<{t}>(x)"),
                    Shape::Number(t) => format!("Ok::<{t}, String>(x as {t})"),
                    _ => unreachable!("a flat list holds numbers"),
                };
                taken.push_str(&format!("        let a{i} = sapling_floats_of(p{i}, n{i}).iter().map(|&x| {each}).collect::<Result<Vec<_>, String>>()?;\n"));
            }
            Shape::Whole(t) => {
                params.push(format!("f{i}: f64"));
                taken.push_str(&format!("        let a{i} = sapling_whole_of::<{t}>(f{i})?;\n"));
            }
            Shape::Number(t) => {
                params.push(format!("f{i}: f64"));
                taken.push_str(&format!("        let a{i} = f{i} as {t};\n"));
            }
            Shape::Truth => {
                params.push(format!("f{i}: f64"));
                taken.push_str(&format!("        let a{i} = f{i} != 0.0;\n"));
            }
            _ => unreachable!("a flat entry is written only for numbers, truths, text, lists of numbers and objects"),
        }
    }
    let (returns, finished, measured) = match returned_shape(output, self_type)? {
        Shape::Text | Shape::TextRef => ("*const u8", "acord_flat_text(a, out_len, err)", true),
        Shape::List(_) | Shape::ListRef(_) => ("*const u8", "acord_flat_numbers(a, out_len, err)", true),
        Shape::Object(_) | Shape::ObjectRef(_) => ("i64", "acord_flat_handle(a, err)", false),
        _ => ("f64", "acord_flat_number(a, err)", false),
    };
    if measured {
        params.push("out_len: *mut usize".to_string());
    }
    params.push("err: *mut Abi".to_string());
    Ok(format!(
        "\n    #[unsafe(no_mangle)]\n    pub extern \"C\" fn {symbol}__flat({params}) -> {returns} {{\n        let a = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Abi, String> {{\n{taken}        let r = {invoked};\n{ret}        }}))\n        .unwrap_or_else(|p| Err(acord_panic_text(p)))\n        .unwrap_or_else(acord_err_abi);\n        {finished}\n    }}\n",
        params = params.join(", "),
        ret = returned(output, self_type)?,
    ))
}

fn given(ty: &syn::Type, self_type: Option<&str>) -> Result<String, String> {
    let named = shape(ty, self_type)?;
    Ok(match named {
        Shape::Nothing => "{ let () = v; Abi::unit() }".to_string(),
        Shape::Object(t) => format!("sapling_object::<{t}>(v)"),
        Shape::ObjectRef(t) => format!("sapling_object::<{t}>(v.clone())"),
        Shape::TextRef => "IntoAbi::into_abi(v.to_string())".to_string(),
        Shape::List(inner) if matches!(*inner, Shape::TextRef) => "IntoAbi::into_abi(v.into_iter().map(|item| item.to_string()).collect::<Vec<String>>())".to_string(),
        Shape::ListRef(_) | Shape::TextListRef => "IntoAbi::into_abi(v.iter().map(|item| item.to_owned()).collect::<Vec<_>>())".to_string(),
        _ => "IntoAbi::into_abi(v)".to_string(),
    })
}

fn substitution(params: &[String], args: &[String], named: &str, map: &mut std::collections::HashMap<String, syn::Type>) -> Result<(), String> {
    if params.len() != args.len() {
        return Err(match params.is_empty() {
            true => format!("`{named}` takes no types, and was given {}", args.len()),
            false => format!("`{named}` is generic over {}; name its types, as `{named}::<{}>`", params.join(", "), params.join(", ")),
        });
    }
    for (param, arg) in params.iter().zip(args) {
        let ty = syn::parse_str::<syn::Type>(arg).map_err(|why| format!("`{arg}` is not a type: {why}"))?;
        map.insert(param.clone(), ty);
    }
    Ok(())
}

struct Substituting<'m>(&'m std::collections::HashMap<String, syn::Type>);

impl syn::visit_mut::VisitMut for Substituting<'_> {
    fn visit_type_mut(&mut self, ty: &mut syn::Type) {
        if let syn::Type::Path(p) = ty
            && p.qself.is_none()
            && let Some(ident) = p.path.get_ident()
            && let Some(given) = self.0.get(&ident.to_string())
        {
            *ty = given.clone();
            return;
        }
        syn::visit_mut::visit_type_mut(self, ty);
    }
}

fn substituted(ty: &syn::Type, map: &std::collections::HashMap<String, syn::Type>) -> syn::Type {
    let mut ty = ty.clone();
    syn::visit_mut::VisitMut::visit_type_mut(&mut Substituting(map), &mut ty);
    ty
}

fn wrapper(symbol: &str, found: &Found) -> Result<String, String> {
    let sig = &found.signature;
    let mut map = std::collections::HashMap::new();
    let fn_params: Vec<String> = sig.generics.type_params().map(|p| p.ident.to_string()).collect();
    let owner = found.named.rsplit_once("::").map(|(owner, _)| owner.to_string()).unwrap_or_default();
    substitution(&fn_params, &found.fn_args, &found.named, &mut map)?;
    substitution(&found.impl_params, &found.owner_args, &owner, &mut map)?;
    if sig.generics.const_params().next().is_some() {
        return Err("takes a const parameter, and a test cannot name one yet".to_string());
    }
    let mut pre = String::new();
    let mut passed = Vec::new();
    let mut tags = Vec::new();
    let mut shapes = Vec::new();
    let self_text = found
        .self_type
        .as_deref()
        .map(|own| syn::parse_str::<syn::Type>(own).map(|ty| substituted(&ty, &map).to_token_stream().to_string()).unwrap_or_else(|_| own.to_string()));
    let self_type = self_text.as_deref();
    for (i, input) in sig.inputs.iter().enumerate() {
        let shape = match input {
            syn::FnArg::Receiver(r) => match (&r.reference, r.mutability) {
                (Some(_), Some(_)) => return Err("takes `&mut self`, and a test cannot lend out something to change".to_string()),
                (Some(_), None) => Shape::ObjectRef(self_type.unwrap_or("Self").to_string()),
                (None, _) => Shape::Object(self_type.unwrap_or("Self").to_string()),
            },
            syn::FnArg::Typed(t) => shape(&substituted(&t.ty, &map), self_type)?,
        };
        tags.push(tag_of(&shape));
        let (binding, pass) = staged(&shape, i);
        pre.push_str(&binding);
        passed.push(pass);
        shapes.push(shape);
    }
    let arity = sig.inputs.len();
    let call = &found.call;
    let unsafe_call = sig.unsafety.is_some();
    let invoked = match unsafe_call {
        true => format!("unsafe {{ {call}({}) }}", passed.join(", ")),
        false => format!("{call}({})", passed.join(", ")),
    };
    let output = match &sig.output {
        syn::ReturnType::Type(arrow, ty) => syn::ReturnType::Type(*arrow, Box::new(substituted(ty, &map))),
        none => none.clone(),
    };
    let kind = returned_tag(&output, self_type)?;
    let written_tags: String = tags.iter().enumerate().map(|(at, tag)| format!("        unsafe {{ *out.add({at}) = {tag}; }}\n")).collect();
    let probes = format!(
        "\n    #[unsafe(no_mangle)]\n    pub extern \"C\" fn {symbol}__kind() -> u16 {{\n        {kind}\n    }}\n\n    #[unsafe(no_mangle)]\n    pub extern \"C\" fn {symbol}__argtags(out: *mut u16) {{\n        let _ = out;\n{written_tags}    }}\n"
    );
    let flat = match shapes.iter().all(flat_argument) && returns_flat(&output, self_type)? {
        true => flat_entry(symbol, &shapes, &invoked, &output, self_type)?,
        false => String::new(),
    };
    Ok(probes + &flat + &format!(
        "\n    #[unsafe(no_mangle)]\n    pub extern \"C\" fn {symbol}(out: *mut Abi, args: *const Abi, n: usize) {{\n        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Abi, String> {{\n        let s: &[Abi] = if n == 0 {{ &[] }} else {{ unsafe {{ std::slice::from_raw_parts(args, n) }} }};\n        if s.len() != {arity} {{\n            return Err(format!(\"`{call}` takes {arity} argument{plural}, and was given {{}}\", s.len()));\n        }}\n{pre}        let r = {invoked};\n{ret}        }}))\n        .unwrap_or_else(|p| Err(acord_panic_text(p)))\n        .unwrap_or_else(acord_err_abi);\n        unsafe {{ std::ptr::write(out, r); }}\n    }}\n",
        plural = if arity == 1 { "" } else { "s" },
        ret = returned(&output, self_type)?,
    ))
}

pub const PRELUDE_EXPORTS: [&str; 4] = ["acord__obj_typename", "acord__obj_reset", "acord__call_reset", "acord__strbuf_reset"];

pub fn exported_for(crate_name: &str, export: &str) -> String {
    format!("acord__{crate_name}__{}", export.strip_prefix("acord__").unwrap_or(export))
}

pub fn abi_module(crate_name: &str) -> String {
    let mut prelude = acord_compile::crate_shim::ABI_PRELUDE
        .replace("#![allow(dead_code)]", "")
        .replace("\nfn ", "\npub fn ");
    for export in PRELUDE_EXPORTS {
        prelude = prelude.replace(
            &format!("#[no_mangle]\npub extern \"C\" fn {export}("),
            &format!("#[unsafe(export_name = \"{}\")]\npub extern \"C\" fn {export}(", exported_for(crate_name, export)),
        );
    }
    let prelude = prelude.replace("#[no_mangle]", "#[unsafe(no_mangle)]");
    format!(
        "\n#[doc(hidden)]\n#[allow(dead_code, unused_imports, unused_variables, clippy::all)]\npub mod {ABI_MODULE} {{\n{prelude}\n{SAPLING_HELPERS}\n}}\n"
    )
}

const SAPLING_HELPERS: &str = r#"
pub fn sapling_number(a: &Abi) -> Result<f64, String> {
    match a.tag {
        1 => Ok(a.num),
        _ => Err("this argument has to be a number".to_string()),
    }
}

pub fn sapling_whole<T: TryFrom<i128>>(a: &Abi) -> Result<T, String> {
    sapling_whole_of(sapling_number(a)?)
}

pub fn sapling_whole_of<T: TryFrom<i128>>(n: f64) -> Result<T, String> {
    if n.fract() != 0.0 || n.abs() > 2f64.powi(53) {
        return Err(format!("{n} is not a whole number this argument can hold"));
    }
    T::try_from(n as i128).map_err(|_| format!("{n} does not fit this argument's type"))
}

pub fn sapling_truth(a: &Abi) -> Result<bool, String> {
    match a.tag {
        2 => Ok(a.num != 0.0),
        _ => Err("this argument has to be true or false".to_string()),
    }
}

pub fn sapling_text(a: &Abi) -> Result<String, String> {
    match a.tag {
        3 => Ok(sapling_text_of(a.ptr, a.len)?.to_string()),
        _ => Err("this argument has to be text".to_string()),
    }
}

pub fn sapling_text_of(ptr: *const u8, len: usize) -> Result<&'static str, String> {
    if len == 0 {
        return Ok("");
    }
    std::str::from_utf8(unsafe { std::slice::from_raw_parts(ptr, len) }).map_err(|e| format!("this argument is not text: {e}"))
}

pub fn sapling_floats_of(ptr: *const f64, len: usize) -> &'static [f64] {
    match len {
        0 => &[],
        _ => unsafe { std::slice::from_raw_parts(ptr, len) },
    }
}

pub fn sapling_items(a: &Abi) -> Result<&[Abi], String> {
    match a.tag {
        7 if a.ptr.is_null() || a.len == 0 => Ok(&[]),
        7 => Ok(unsafe { std::slice::from_raw_parts(a.ptr as *const Abi, a.len) }),
        _ => Err("this argument has to be a list".to_string()),
    }
}

pub fn sapling_object<T: 'static>(v: T) -> Abi {
    Abi::handle(acord_obj_store(Box::new(v), std::any::type_name::<T>()))
}
"#;
