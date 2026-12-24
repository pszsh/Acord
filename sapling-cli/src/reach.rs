use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use quote::ToTokens;

use crate::test_file::{Block, Entry, TestFile};

pub struct Reached {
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
    pub module: Vec<String>,
}

impl Place {
    pub fn of(source: &Path) -> Result<Place, String> {
        let crate_root = crate::paths::crate_root(source)?;
        let module = crate::paths::module_of(&crate_root, &source.display().to_string())
            .ok_or_else(|| format!("{} sits outside its crate's src", source.display()))?;
        let module = module.split("::").filter(|m| !m.is_empty()).map(str::to_string).collect();
        Ok(Place { source: source.to_path_buf(), crate_root, module })
    }

    fn file_for(&self, module: &[String]) -> Option<PathBuf> {
        let src = self.crate_root.join("src");
        if module.is_empty() {
            return ["lib.rs", "main.rs"].iter().map(|f| src.join(f)).find(|p| p.is_file());
        }
        let joined: PathBuf = module.iter().collect();
        [joined.with_extension("rs"), joined.join("mod.rs")].into_iter().find(|relative| named_exactly(&src, relative)).map(|relative| src.join(relative))
    }
}

fn named_exactly(root: &Path, relative: &Path) -> bool {
    let mut at = root.to_path_buf();
    for part in relative.components() {
        let listed = std::fs::read_dir(&at).map(|entries| entries.flatten().any(|entry| entry.file_name() == part.as_os_str())).unwrap_or(false);
        if !listed {
            return false;
        }
        at.push(part);
    }
    at.is_file()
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
            while path.ends_with("::") && chars.get(at) == Some(&'<') {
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
                while at < chars.len() && (chars[at].is_alphanumeric() || chars[at] == '_' || (chars[at] == ':' && chars.get(at + 1) == Some(&':'))) {
                    at += if chars[at] == ':' { 2 } else { 1 };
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
            let wanted = is_call && !after_dot;
            if wanted && !defining && !KEYWORDS.contains(&path.as_str()) {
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

pub(crate) fn cordial_texts(file: &TestFile) -> Vec<String> {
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
    others: Vec<String>,
    fn_args: Vec<String>,
    owner_args: Vec<String>,
    named: String,
    file: Option<PathBuf>,
}

impl Found {
    fn plain(call: String, signature: syn::Signature) -> Found {
        Found {
            named: call.clone(),
            call,
            signature,
            self_type: None,
            others: Vec::new(),
            fn_args: Vec::new(),
            owner_args: Vec::new(),
            file: None,
        }
    }

    fn value(call: String, name: &str, ty: &syn::Type) -> Found {
        let mut signature: syn::Signature = syn::parse_quote!(fn value() -> #ty);
        signature.ident = syn::Ident::new(name, signature.ident.span());
        Found::plain(call, signature)
    }

    fn in_file(self, file: &Path) -> Found {
        Found { file: Some(file.to_path_buf()), ..self }
    }

    fn program(&self) -> Option<Program> {
        Some(Program { file: self.file.clone()?, owner: self.self_type.clone(), name: self.signature.ident.to_string() })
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

fn located(target: &str, place: &Place, source: &syn::File) -> Result<Option<Found>, String> {
    let typed = turbofished(target);
    let Some(mut found) = find(&typed.bare, place, source)? else { return Ok(None) };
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
    let source = parsed_file(&place.source)?;
    let aliases = aliases(file);
    let texts = cordial_texts(file);
    let mut stands_for = BTreeMap::new();
    let named: BTreeSet<String> = aliases.keys().cloned().chain(targets(file).into_iter().map(|(_, t)| t)).chain(texts.iter().flat_map(|t| called(t))).collect();
    for name in named {
        let target = aliases.get(&name).cloned().unwrap_or_else(|| name.clone());
        if let Ok(Some(found)) = located(&target, place, &source) {
            stands_for.insert(name, found.program().into_iter().collect());
        }
    }
    Ok(Reached { stands_for })
}

fn parsed_file(path: &Path) -> Result<syn::File, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    syn::parse_file(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn called_as(found: Option<Found>, call: &str) -> Option<Found> {
    found.map(|mut found| {
        found.call = call.to_string();
        found
    })
}

fn find(target: &str, place: &Place, source: &syn::File) -> Result<Option<Found>, String> {
    let segments = split_path(target);
    let Some((last, owner)) = segments.split_last() else { return Ok(None) };
    if let Some(found) = in_dependency(&segments, target, place)? {
        return Ok(Some(found));
    }
    if owner.is_empty() {
        return match in_items(&source.items, last, None) {
            Some(found) => Ok(Some(found.in_file(&place.source))),
            None => imported(last, place, source),
        };
    }
    let owner_text = owner.join("::");
    if let Some(found) = in_items(&source.items, last, Some(&owner_text)) {
        return Ok(Some(found.in_file(&place.source)));
    }
    if let Some(found) = in_any_file(place, last, &owner_text)? {
        return Ok(Some(found));
    }
    if let Some(full) = imported_path(&owner[0], source) {
        let joined: Vec<String> = full.into_iter().chain(owner[1..].iter().cloned()).chain(std::iter::once(last.clone())).collect();
        let joined = joined.join("::");
        if joined != target
            && let Some(found) = called_as(find(&joined, place, source)?, &joined)
        {
            return Ok(Some(found));
        }
    }
    let (module, rest) = absolute_module(owner, place);
    let Some(file) = place.file_for(&module) else { return Ok(None) };
    let parsed = parsed_file(&file)?;
    let owner = (!rest.is_empty()).then(|| rest.join("::"));
    let found = match in_items(&parsed.items, last, owner.as_deref()) {
        Some(found) => Some(found.in_file(&file)),
        None => match owner.as_deref() {
            Some(owner) => match derived_default(&parsed.items, last, owner) {
                Some(found) => Some(found.in_file(&file)),
                None => {
                    let tail: Vec<String> = rest[1..].iter().cloned().chain(std::iter::once(last.clone())).collect();
                    reexported(&rest[0], &tail, &module, place, &parsed)?
                }
            },
            None => reexported(last, &[], &module, place, &parsed)?,
        },
    };
    Ok(called_as(found, target))
}

fn derived_default(items: &[syn::Item], name: &str, owner: &str) -> Option<Found> {
    if name != "default" {
        return None;
    }
    let derives_default = |attrs: &[syn::Attribute]| {
        attrs.iter().filter(|a| a.path().is_ident("derive")).any(|a| a.to_token_stream().to_string().split(|c: char| !c.is_alphanumeric()).any(|word| word == "Default"))
    };
    let named = items.iter().any(|item| match item {
        syn::Item::Struct(st) => st.ident == owner && st.generics.params.is_empty() && derives_default(&st.attrs),
        syn::Item::Enum(en) => en.ident == owner && en.generics.params.is_empty() && derives_default(&en.attrs),
        _ => false,
    });
    let signature: syn::Signature = syn::parse_str(&format!("fn default() -> {owner}")).ok()?;
    named.then(|| Found::plain(format!("{owner}::default"), signature))
}

fn reexported(name: &str, tail: &[String], module: &[String], place: &Place, source: &syn::File) -> Result<Option<Found>, String> {
    let in_crate = |path: Vec<String>| std::iter::once("crate".to_string()).chain(path).chain(tail.iter().cloned()).collect::<Vec<_>>().join("::");
    let uses = source.items.iter().filter_map(|item| match item {
        syn::Item::Use(used) => Some(used),
        _ => None,
    });
    for used in uses.clone() {
        let mut paths = Vec::new();
        flatten_use(&used.tree, Vec::new(), &mut paths);
        if let Some((path, _)) = paths.into_iter().find(|(_, bound)| bound == name) {
            return find(&in_crate(resolved_use(&path, module)), place, source);
        }
    }
    for used in uses.filter(|used| !matches!(used.vis, syn::Visibility::Inherited)) {
        let mut globs = Vec::new();
        globs_of(&used.tree, Vec::new(), &mut globs);
        for glob in globs {
            let through = resolved_use(&glob, module);
            if through == module {
                continue;
            }
            if let Some(found) = find(&in_crate(through.into_iter().chain(std::iter::once(name.to_string())).collect()), place, source)? {
                return Ok(Some(found));
            }
        }
    }
    Ok(None)
}

fn in_dependency(segments: &[String], target: &str, place: &Place) -> Result<Option<Found>, String> {
    let Some(first) = segments.first() else { return Ok(None) };
    if segments.len() < 2 || matches!(first.as_str(), "crate" | "self" | "super") {
        return Ok(None);
    }
    let Some(root) = dependency_roots(&place.crate_root)?.get(first).cloned() else { return Ok(None) };
    let lib = root.join("src").join("lib.rs");
    let there = Place::of(&lib)?;
    let parsed = parsed_file(&lib)?;
    let inner = std::iter::once("crate".to_string()).chain(segments[1..].iter().cloned()).collect::<Vec<_>>().join("::");
    Ok(called_as(find(&inner, &there, &parsed)?, target))
}

fn dependency_roots(crate_root: &Path) -> Result<BTreeMap<String, PathBuf>, String> {
    static KNOWN: std::sync::Mutex<BTreeMap<PathBuf, BTreeMap<String, PathBuf>>> = std::sync::Mutex::new(BTreeMap::new());
    let mut known = KNOWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(roots) = known.get(crate_root) {
        return Ok(roots.clone());
    }
    let roots = metadata_libraries(crate_root)?;
    known.insert(crate_root.to_path_buf(), roots.clone());
    Ok(roots)
}

fn metadata_libraries(crate_root: &Path) -> Result<BTreeMap<String, PathBuf>, String> {
    let manifest = crate_root.join("Cargo.toml");
    let failed = |why: &str| format!("`cargo metadata` for {}: {why}", manifest.display());
    let ran = std::process::Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--manifest-path"])
        .arg(&manifest)
        .output()
        .map_err(|e| failed(&format!("did not start: {e}")))?;
    if !ran.status.success() {
        return Err(failed(String::from_utf8_lossy(&ran.stderr).trim()));
    }
    let metadata = serde_json::from_slice::<serde_json::Value>(&ran.stdout).map_err(|e| failed(&format!("its output is not JSON: {e}")))?;
    let packages = metadata["packages"].as_array().ok_or_else(|| failed("its output lists no packages"))?;
    let root_of = |id: &str| {
        packages
            .iter()
            .find(|package| package["id"].as_str() == Some(id))
            .and_then(|package| package["manifest_path"].as_str())
            .and_then(|manifest| Path::new(manifest).parent().map(Path::to_path_buf))
    };
    let own = manifest.canonicalize().map_err(|e| failed(&e.to_string()))?;
    let own_id = packages
        .iter()
        .find(|package| package["manifest_path"].as_str().and_then(|m| Path::new(m).canonicalize().ok()).as_ref() == Some(&own))
        .and_then(|package| package["id"].as_str())
        .ok_or_else(|| failed("its output does not list this crate"))?;
    let nodes = metadata["resolve"]["nodes"].as_array().ok_or_else(|| failed("its output has no resolve graph"))?;
    let node = nodes.iter().find(|node| node["id"].as_str() == Some(own_id)).ok_or_else(|| failed("its resolve graph does not hold this crate"))?;
    node["deps"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|dep| match (dep["name"].as_str(), dep["pkg"].as_str().and_then(root_of)) {
            (Some(name), Some(root)) => Ok((name.to_string(), root)),
            _ => Err(failed(&format!("a dependency in its resolve graph has no name or package: {dep}"))),
        })
        .collect()
}

fn in_any_file(place: &Place, name: &str, owner: &str) -> Result<Option<Found>, String> {
    let mut stack = vec![place.crate_root.join("src")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            if !text.contains(name) {
                continue;
            }
            let parsed = syn::parse_file(&text).map_err(|e| format!("{}: {e}", path.display()))?;
            if let Some(found) = in_items(&parsed.items, name, Some(owner)) {
                return Ok(Some(from_crate_root(found, &place.crate_root, &path).in_file(&path)));
            }
        }
    }
    Ok(None)
}

fn from_crate_root(mut found: Found, crate_root: &Path, file: &Path) -> Found {
    let module = crate::paths::module_of(crate_root, &file.display().to_string()).unwrap_or_default();
    let prefix = match module.trim_matches(':') {
        "" => "crate".to_string(),
        module => format!("crate::{module}"),
    };
    if !found.call.starts_with('<') {
        found.call = format!("{prefix}::{}", found.call);
    }
    found.self_type = found.self_type.map(|own| match own.starts_with('<') {
        true => own,
        false => format!("{prefix}::{own}"),
    });
    found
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

fn imported_path(name: &str, source: &syn::File) -> Option<Vec<String>> {
    source.items.iter().find_map(|item| {
        let syn::Item::Use(used) = item else { return None };
        let mut paths = Vec::new();
        flatten_use(&used.tree, Vec::new(), &mut paths);
        paths.into_iter().find(|(path, bound)| bound == name && !matches!(path.first().map(String::as_str), Some("self" | "super"))).map(|(path, _)| path)
    })
}

fn imported(name: &str, place: &Place, source: &syn::File) -> Result<Option<Found>, String> {
    for item in &source.items {
        let syn::Item::Use(used) = item else { continue };
        let mut paths = Vec::new();
        flatten_use(&used.tree, Vec::new(), &mut paths);
        for (path, bound) in paths {
            if bound != name || matches!(path.first().map(String::as_str), Some("self" | "super")) {
                continue;
            }
            return Ok(called_as(find(&path.join("::"), place, source)?, name));
        }
    }
    Ok(None)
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
                return Some(Found::plain(name.to_string(), f.sig.clone()));
            }
            (syn::Item::Const(c), None) if c.ident == name => {
                return Some(Found::value(name.to_string(), name, &c.ty));
            }
            (syn::Item::Static(s), None) if s.ident == name && matches!(s.mutability, syn::StaticMutability::None) => {
                return Some(Found::value(name.to_string(), name, &s.ty));
            }
            (syn::Item::Enum(e), Some(owner))
                if e.ident == owner && e.generics.params.is_empty() && e.variants.iter().any(|v| v.ident == name && matches!(v.fields, syn::Fields::Unit)) =>
            {
                let ident = &e.ident;
                return Some(Found::value(format!("{owner}::{name}"), name, &syn::parse_quote!(#ident)));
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
                    if let syn::ImplItem::Const(c) = inner
                        && c.ident == name
                        && imp.trait_.is_none()
                    {
                        matched.push(Found { self_type: Some(self_type.clone()), ..Found::value(format!("{bare_self}::{name}"), name, &c.ty) });
                    }
                    if let syn::ImplItem::Fn(f) = inner
                        && f.sig.ident == name
                    {
                        let call = match &imp.trait_ {
                            Some((_, path, _)) => format!("<{self_type} as {}>::{name}", path.to_token_stream().to_string().replace(' ', "")),
                            None => format!("{bare_self}::{name}"),
                        };
                        matched.push(Found { self_type: Some(self_type.clone()), ..Found::plain(call, f.sig.clone()) });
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

fn resolved_use(path: &[String], module: &[String]) -> Vec<String> {
    match path.first().map(String::as_str) {
        Some("crate") => path[1..].to_vec(),
        Some("self") => module.iter().cloned().chain(path[1..].iter().cloned()).collect(),
        Some("super") => module[..module.len().saturating_sub(1)].iter().cloned().chain(path[1..].iter().cloned()).collect(),
        _ => module.iter().cloned().chain(path.iter().cloned()).collect(),
    }
}

fn globs_of(tree: &syn::UseTree, prefix: Vec<String>, out: &mut Vec<Vec<String>>) {
    match tree {
        syn::UseTree::Path(p) => {
            let mut next = prefix;
            next.push(p.ident.to_string());
            globs_of(&p.tree, next, out);
        }
        syn::UseTree::Group(g) => {
            for inner in &g.items {
                globs_of(inner, prefix.clone(), out);
            }
        }
        syn::UseTree::Glob(_) => out.push(prefix),
        syn::UseTree::Name(_) | syn::UseTree::Rename(_) => {}
    }
}
