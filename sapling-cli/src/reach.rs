use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use quote::ToTokens;

use crate::test_file::{Block, Entry, TestFile};

pub const MODULE: &str = "__sapling";
pub const ABI_MODULE: &str = "__sapling_abi";

pub struct Reached {
    pub source: PathBuf,
    pub modules: Vec<(PathBuf, String)>,
    pub symbols: BTreeMap<String, String>,
    pub paths: BTreeMap<String, Vec<String>>,
    pub values: BTreeSet<String>,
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
    named_in(text, Named::Calls)
}

pub fn methods_called(text: &str) -> Vec<String> {
    named_in(text, Named::Methods)
}

pub fn values_named(text: &str) -> Vec<String> {
    named_in(text, Named::Values)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Named {
    Calls,
    Methods,
    Values,
}

fn named_in(text: &str, kind: Named) -> Vec<String> {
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
            let wanted = match kind {
                Named::Calls => is_call && !after_dot,
                Named::Methods => is_call && after_dot,
                Named::Values => !is_call && !after_dot && path.contains("::") && !path.starts_with("cord::"),
            };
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

fn defined(text: &str) -> Vec<String> {
    let words: Vec<&str> = text.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    words.windows(2).filter(|w| matches!(w[0], "let" | "const")).map(|w| w[1].to_string()).collect()
}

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
    impl_params: Vec<String>,
    others: Vec<String>,
    fn_args: Vec<String>,
    owner_args: Vec<String>,
    named: String,
    file: Option<PathBuf>,
    value: bool,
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
            value: false,
        }
    }

    fn value(call: String, name: &str, ty: &syn::Type) -> Found {
        let mut signature: syn::Signature = syn::parse_quote!(fn value() -> #ty);
        signature.ident = syn::Ident::new(name, signature.ident.span());
        Found { value: true, ..Found::plain(call, signature) }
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

    for (line, target) in targets(file) {
        if located(target.as_str(), place, &source).map_err(|why| format!("{}:{line}: {why}", file.path.display()))?.is_none() {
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

    let mut wrappers: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut symbols = BTreeMap::new();
    let mut paths = BTreeMap::new();
    for name in wanted {
        let target = aliases.get(&name).cloned().unwrap_or_else(|| name.clone());
        let found = located(&target, place, &source)
            .map_err(|why| format!("{}: {why}", file.path.display()))?
            .ok_or_else(|| format!("{}: `{name}` is no function {} can see", file.path.display(), place.source.display()))?;
        let symbol = symbol_for(place, &name);
        let beside = found.file.clone().filter(|defined| defined.starts_with(place.crate_root.join("src"))).unwrap_or_else(|| place.source.clone());
        let foreign = foreign_of(&found, place)?;
        wrappers.entry(beside).or_default().push_str(&wrapper(&symbol, &found, foreign.as_ref()).map_err(|why| format!("{}: `{name}`: {why}", file.path.display()))?);
        paths.insert(name.clone(), crate_path_for(place, &name));
        symbols.insert(name, symbol);
    }
    let mut values = BTreeSet::new();
    for name in texts.iter().flat_map(|text| values_named(text)).collect::<BTreeSet<String>>() {
        let found = located(&name, place, &source)
            .map_err(|why| format!("{}: {why}", file.path.display()))?
            .ok_or_else(|| format!("{}: `{name}` names nothing {} can see", file.path.display(), place.source.display()))?;
        if !found.value {
            return Err(format!("{}: `{name}` is a function, so a check has to call it", file.path.display()));
        }
        let symbol = symbol_for(place, &name);
        let beside = found.file.clone().filter(|defined| defined.starts_with(place.crate_root.join("src"))).unwrap_or_else(|| place.source.clone());
        let foreign = foreign_of(&found, place)?;
        wrappers.entry(beside).or_default().push_str(&wrapper(&symbol, &found, foreign.as_ref()).map_err(|why| format!("{}: `{name}`: {why}", file.path.display()))?);
        paths.insert(name.clone(), crate_path_for(place, &name));
        symbols.insert(name.clone(), symbol);
        values.insert(name);
    }

    let own_name = format!("{MODULE}_{}", place.module.join("_"));
    let modules = wrappers
        .into_iter()
        .map(|(beside, wrapped)| {
            let name = if beside == place.source { MODULE.to_string() } else { own_name.clone() };
            (beside, format!("\n#[doc(hidden)]\n#[allow(dead_code, unused_imports, unused_variables, unused_parens, clippy::all)]\npub mod {name} {{\n    use super::*;\n    use crate::{ABI_MODULE}::*;\n{wrapped}}}\n"))
        })
        .collect();
    let mut stands_for = BTreeMap::new();
    let named: BTreeSet<String> = aliases.keys().cloned().chain(targets(file).into_iter().map(|(_, t)| t)).chain(texts.iter().flat_map(|t| called(t))).collect();
    for name in named {
        let target = aliases.get(&name).cloned().unwrap_or_else(|| name.clone());
        if let Ok(Some(found)) = located(&target, place, &source) {
            stands_for.insert(name, found.program().into_iter().collect());
        }
    }
    Ok(Reached { source: place.source.clone(), modules, symbols, paths, values, stands_for })
}

pub fn crate_path_for(place: &Place, name: &str) -> Vec<String> {
    let mut path = vec!["sapling".to_string(), place.crate_name.clone()];
    path.extend(place.module.iter().cloned());
    path.push(name.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect());
    path
}

fn symbol_for(place: &Place, name: &str) -> String {
    acord_scion::crate_shim::mangle(&crate_path_for(place, name))
}

fn tag_of(shape: &Shape) -> String {
    use acord_scion::crate_shim::{TAG_FIXED, TAG_OBJECT, TAG_REF, TAG_SEQ};
    let seq = |inner: &Shape| format!("({TAG_SEQ} | (({} & 0xff) << 8))", tag_of(inner));
    match shape {
        Shape::Nothing => "6".to_string(),
        Shape::Number(_) | Shape::Whole(_) => "1".to_string(),
        Shape::Truth => "2".to_string(),
        Shape::Text | Shape::Path => "3".to_string(),
        Shape::TextRef | Shape::PathRef => format!("{}", 3 | TAG_REF),
        Shape::List(inner) | Shape::Maybe(inner) => seq(inner),
        Shape::ListRef(inner) => format!("({} | {TAG_REF})", seq(inner)),
        Shape::Array(inner, _) => format!("({} | {TAG_FIXED})", seq(inner)),
        Shape::ArrayRef(inner, _) => format!("({} | {})", seq(inner), TAG_FIXED | TAG_REF),
        Shape::TextListRef => format!("({} | {TAG_REF})", seq(&Shape::Text)),
        Shape::Object(_) => format!("{TAG_OBJECT}"),
        Shape::ObjectRef(_) | Shape::ObjectMut(_) => format!("{}", TAG_OBJECT | TAG_REF),
        Shape::Tuple(_) => format!("{TAG_SEQ}"),
        Shape::Named(t) => format!("(&sapling_as::<{t}>()).tag()"),
        Shape::NamedRef(t) | Shape::NamedMut(t) => format!("((&sapling_as::<{t}>()).tag() | {TAG_REF})"),
    }
}

fn borrows_its_arguments(shape: &Shape) -> bool {
    match shape {
        Shape::Named(t) => t.replace("'static", "").contains('\''),
        Shape::List(inner) | Shape::Array(inner, _) | Shape::Maybe(inner) => borrows_its_arguments(inner),
        Shape::Tuple(items) => items.iter().any(borrows_its_arguments),
        _ => false,
    }
}

fn returned_shape_tag(shape: &Shape) -> String {
    match borrows_its_arguments(shape) {
        true => tag_of(&Shape::Text),
        false => tag_of(shape),
    }
}

fn returned_tag(output: &syn::ReturnType, self_type: Option<&str>) -> Result<String, String> {
    let syn::ReturnType::Type(_, ty) = output else { return Ok("6".to_string()) };
    if let syn::Type::Path(p) = &**ty
        && last_ident(p) == "Result"
    {
        return Ok(format!("({} | {})", returned_shape_tag(&shape(&only_argument(p)?, self_type)?), acord_scion::crate_shim::TAG_FALLIBLE));
    }
    Ok(returned_shape_tag(&shape(ty, self_type)?))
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
    let module = crate::sandbox::module_of(crate_root, &file.display().to_string()).unwrap_or_default();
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
                        let impl_params = imp.generics.type_params().map(|p| p.ident.to_string()).collect();
                        matched.push(Found { self_type: Some(self_type.clone()), impl_params, ..Found::value(format!("{bare_self}::{name}"), name, &c.ty) });
                    }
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
    Array(Box<Shape>, String),
    ArrayRef(Box<Shape>, String),
    TextListRef,
    Maybe(Box<Shape>),
    Object(String),
    ObjectRef(String),
    ObjectMut(String),
    Named(String),
    NamedRef(String),
    NamedMut(String),
    Tuple(Vec<Shape>),
    Path,
    PathRef,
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
        syn::Type::Reference(r) if r.mutability.is_some() => match shape(&r.elem, self_type)? {
            Shape::Named(t) => Ok(Shape::NamedMut(t)),
            _ => Err(format!("takes `{}`, and a test lends out only an object to change", written(ty))),
        },
        syn::Type::Reference(r) => match &*r.elem {
            syn::Type::Path(p) if p.path.is_ident("str") => Ok(Shape::TextRef),
            syn::Type::Path(p) if p.path.is_ident("String") => Ok(Shape::TextRef),
            syn::Type::Path(p) if matches!(last_ident(p).as_str(), "Path" | "PathBuf") => Ok(Shape::PathRef),
            syn::Type::Slice(s) => match &*s.elem {
                syn::Type::Reference(inner) if matches!(&*inner.elem, syn::Type::Path(p) if p.path.is_ident("str")) => Ok(Shape::TextListRef),
                elem => Ok(Shape::ListRef(Box::new(shape(elem, self_type)?))),
            },
            syn::Type::Path(p) if last_ident(p) == "Vec" => Ok(Shape::ListRef(Box::new(shape(&only_argument(p)?, self_type)?))),
            syn::Type::Array(a) => Ok(Shape::ArrayRef(Box::new(shape(&a.elem, self_type)?), a.len.to_token_stream().to_string())),
            elem => Ok(Shape::NamedRef(written(elem))),
        },
        syn::Type::Path(p) => {
            let last = last_ident(p);
            match last.as_str() {
                "f64" | "f32" => Ok(Shape::Number(last)),
                "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64" | "u128" | "usize" => Ok(Shape::Whole(last)),
                "bool" => Ok(Shape::Truth),
                "String" => Ok(Shape::Text),
                "PathBuf" => Ok(Shape::Path),
                "Vec" => Ok(Shape::List(Box::new(shape(&only_argument(p)?, self_type)?))),
                "Option" => Ok(Shape::Maybe(Box::new(shape(&only_argument(p)?, self_type)?))),
                _ => Ok(Shape::Named(written(ty))),
            }
        }
        syn::Type::Array(a) => Ok(Shape::Array(Box::new(shape(&a.elem, self_type)?), a.len.to_token_stream().to_string())),
        syn::Type::Tuple(t) if t.elems.is_empty() => Ok(Shape::Nothing),
        syn::Type::Tuple(t) => Ok(Shape::Tuple(t.elems.iter().map(|item| shape(item, self_type)).collect::<Result<_, _>>()?)),
        syn::Type::ImplTrait(_) => Err(format!("takes `{}`, and a test can only pass a type it can name", written(ty))),
        other => Ok(Shape::Named(written(other))),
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
        Shape::Path | Shape::PathRef => format!("std::path::PathBuf::from(sapling_text({cell})?)"),
        Shape::List(inner) | Shape::ListRef(inner) => {
            format!("sapling_items({cell})?.iter().map(|item| Ok::<_, String>({})).collect::<Result<Vec<_>, String>>()?", owned(inner, "item"))
        }
        Shape::Array(inner, length) | Shape::ArrayRef(inner, length) => format!(
            "<[_; {length}]>::try_from(sapling_items({cell})?.iter().map(|item| Ok::<_, String>({})).collect::<Result<Vec<_>, String>>()?).map_err(|items: Vec<_>| format!(\"takes {length} items, and was given {{}}\", items.len()))?",
            owned(inner, "item")
        ),
        Shape::TextListRef => format!("sapling_items({cell})?.iter().map(sapling_text).collect::<Result<Vec<String>, String>>()?"),
        Shape::Maybe(inner) => format!("match sapling_items({cell})?.first() {{ Some(item) => Some({}), None => None }}", owned(inner, "item")),
        Shape::Object(t) => format!("acord_obj_cloned::<{t}>({cell})"),
        Shape::ObjectRef(t) | Shape::ObjectMut(t) => format!("acord_obj_ref::<{t}>(&acord_obj_lent(&acord_obj_held({cell}))).clone()"),
        Shape::Tuple(items) => {
            let count = items.len();
            let taken: String = items.iter().enumerate().map(|(i, item)| format!("{}, ", owned(item, &format!("&items[{i}]")))).collect();
            format!(
                "{{ let items = sapling_items({cell})?; if items.len() != {count} {{ return Err(format!(\"takes {count} items, and was given {{}}\", items.len())); }} ({taken}) }}"
            )
        }
        Shape::Named(t) => format!("match (&sapling_as::<{t}>()).value({cell}) {{ Some(v) => v?, None => acord_obj_cloned::<{t}>({cell}) }}"),
        Shape::NamedRef(t) | Shape::NamedMut(t) => format!(
            "match (&sapling_as::<{t}>()).value({cell}) {{ Some(v) => v?, None => acord_obj_ref::<{t}>(&acord_obj_lent(&acord_obj_held({cell}))).clone() }}"
        ),
    }
}

fn staged(shape: &Shape, i: usize) -> (String, String, String) {
    let cell = format!("&s[{i}]");
    match shape {
        Shape::Object(t) => return (format!("        let h{i} = acord_obj_held({cell});\n        let a{i}: {t} = {};\n", moved_or_cloned(t, &format!("h{i}"))), format!("a{i}"), String::new()),
        Shape::Named(t) => {
            return (
                format!(
                    "        let a{i}: {t} = match (&sapling_as::<{t}>()).value({cell}) {{\n            Some(v) => v?,\n            None => {{\n                let h{i} = acord_obj_held({cell});\n                {}\n            }}\n        }};\n",
                    moved_or_cloned(t, &format!("h{i}"))
                ),
                format!("a{i}"),
                String::new(),
            );
        }
        Shape::List(inner) => {
            if let Shape::Named(t) = &**inner {
                return (
                    format!("        let a{i}: Vec<{t}> = sapling_items({cell})?.iter().map(|item| match (&sapling_as::<{t}>()).value(item) {{ Some(v) => v, None => acord_obj_take::<{t}>(&acord_obj_held(item)) }}).collect::<Result<_, String>>()?;\n"),
                    format!("a{i}"),
                    String::new(),
                );
            }
        }
        Shape::ListRef(inner) => {
            if let Shape::Named(t) = &**inner {
                return (
                    format!("        let mut h{i}: Vec<AcordHeld> = Vec::new();\n        let a{i}: Vec<{t}> = sapling_items({cell})?.iter().map(|item| match (&sapling_as::<{t}>()).value(item) {{\n            Some(v) => v,\n            None => {{\n                let held = acord_obj_held(item);\n                let taken = acord_obj_take::<{t}>(&held);\n                h{i}.push(held);\n                taken\n            }}\n        }}).collect::<Result<_, String>>()?;\n"),
                    format!("&a{i}"),
                    format!("        for (held, object) in h{i}.iter().zip(a{i}) {{\n            acord_obj_restore(held, object);\n        }}\n"),
                );
            }
        }
        _ => {}
    }
    let (binding, pass) = staged_borrowed(shape, i);
    (binding, pass, String::new())
}

fn moved_or_cloned(t: &str, held: &str) -> String {
    format!("match {{ let lent = acord_obj_lent(&{held}); let any: &dyn std::any::Any = &**lent; any.downcast_ref::<{t}>().and_then(|held| (&AcordCloneProbe(held)).cloned()) }} {{ Some(copy) => copy, None => acord_obj_take::<{t}>(&{held})? }}")
}

fn staged_borrowed(shape: &Shape, i: usize) -> (String, String) {
    let cell = format!("&s[{i}]");
    match shape {
        Shape::TextRef | Shape::PathRef => (format!("        let a{i} = {};\n", owned(shape, &cell)), format!("&a{i}")),
        Shape::ListRef(_) | Shape::ArrayRef(..) => (format!("        let a{i} = {};\n", owned(shape, &cell)), format!("&a{i}")),
        Shape::TextListRef => (
            format!("        let a{i} = {};\n        let b{i}: Vec<&str> = a{i}.iter().map(String::as_str).collect();\n", owned(shape, &cell)),
            format!("&b{i}"),
        ),
        Shape::ObjectRef(t) => (
            format!("        let h{i} = acord_obj_held({cell});\n        let g{i} = acord_obj_lent(&h{i});\n"),
            format!("acord_obj_ref::<{t}>(&g{i})"),
        ),
        Shape::ObjectMut(t) => (
            format!("        let h{i} = acord_obj_held({cell});\n        let mut g{i} = acord_obj_lent_mut(&h{i});\n"),
            format!("acord_obj_mut::<{t}>(&mut g{i})"),
        ),
        Shape::NamedRef(t) => (
            format!(
                "        let a{i}: Option<{t}> = (&sapling_as::<{t}>()).value({cell}).transpose()?;\n        let h{i}: Option<AcordHeld> = match a{i} {{ Some(_) => None, None => Some(acord_obj_held({cell})) }};\n        let g{i} = h{i}.as_ref().map(acord_obj_lent);\n"
            ),
            format!("match (&a{i}, &g{i}) {{ (Some(v), _) => v, (None, Some(g)) => acord_obj_ref::<{t}>(g), (None, None) => unreachable!(\"an argument is a value or a lent object\") }}"),
        ),
        Shape::NamedMut(t) => (
            format!(
                "        if (&sapling_as::<{t}>()).tag() != {} {{\n            return Err(\"takes `&mut {t}`, and a test lends out only an object to change\".to_string());\n        }}\n        let h{i} = acord_obj_held({cell});\n        let mut g{i} = acord_obj_lent_mut(&h{i});\n",
                acord_scion::crate_shim::TAG_OBJECT
            ),
            format!("acord_obj_mut::<{t}>(&mut g{i})"),
        ),
        Shape::Maybe(inner) => match &**inner {
            Shape::NamedRef(t) => (
                format!(
                    "        let c{i} = sapling_items({cell})?.first();\n        let a{i}: Option<{t}> = match c{i} {{ Some(item) => (&sapling_as::<{t}>()).value(item).transpose()?, None => None }};\n        let h{i}: Option<AcordHeld> = match (c{i}, &a{i}) {{ (Some(item), None) => Some(acord_obj_held(item)), _ => None }};\n        let g{i} = h{i}.as_ref().map(acord_obj_lent);\n"
                ),
                format!("a{i}.as_ref().or(g{i}.as_ref().map(|g| acord_obj_ref::<{t}>(g)))"),
            ),
            Shape::TextRef | Shape::PathRef | Shape::ListRef(_) => (format!("        let a{i} = {};\n", owned(shape, &cell)), format!("a{i}.as_deref()")),
            Shape::ArrayRef(..) => (format!("        let a{i} = {};\n", owned(shape, &cell)), format!("a{i}.as_ref()")),
            _ => (format!("        let a{i} = {};\n", owned(shape, &cell)), format!("a{i}")),
        },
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
            _ => "(&AcordDisplayProbe(&e)).told()",
        };
        let ok = only_argument(p)?;
        return Ok(format!(
            "        match r {{\n            Ok(v) => Ok({}),\n            Err(e) => Err({told}),\n        }}\n",
            given_back(&ok, self_type)?
        ));
    }
    Ok(format!("        let v = r;\n        Ok({})\n", given_back(ty, self_type)?))
}

fn given_back(ty: &syn::Type, self_type: Option<&str>) -> Result<String, String> {
    let returned = shape(ty, self_type)?;
    match borrows_its_arguments(&returned) {
        true => Ok("IntoAbi::into_abi(format!(\"{v:?}\"))".to_string()),
        false => Ok(given_shape(&returned)),
    }
}

fn flat_passable(shape: &Shape) -> bool {
    matches!(shape, Shape::Number(_) | Shape::Whole(_) | Shape::Truth | Shape::Text | Shape::TextRef | Shape::Object(_) | Shape::ObjectRef(_) | Shape::ObjectMut(_))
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
                taken.push_str(&format!("        let h{i} = acord_obj_at(o{i} as u64);\n        let a{i}: {t} = {};\n", moved_or_cloned(t, &format!("h{i}"))));
            }
            Shape::ObjectRef(_) => {
                params.push(format!("o{i}: i64"));
                taken.push_str(&format!("        let h{i} = acord_obj_at(o{i} as u64);\n        let g{i} = acord_obj_lent(&h{i});\n"));
            }
            Shape::ObjectMut(_) => {
                params.push(format!("o{i}: i64"));
                taken.push_str(&format!("        let h{i} = acord_obj_at(o{i} as u64);\n        let mut g{i} = acord_obj_lent_mut(&h{i});\n"));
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
        Shape::Object(_) | Shape::ObjectRef(_) | Shape::ObjectMut(_) => ("i64", "acord_flat_handle(a, err)", false),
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

const GIVEN_NAMED: &str = "match (&sapling_as_of(&v)).give(v) { Ok(given) => given, Err(v) => sapling_object!(v) }";

fn given_shape(named: &Shape) -> String {
    match named {
        Shape::Nothing => "{ let () = v; Abi::unit() }".to_string(),
        Shape::Object(_) => "sapling_object!(v)".to_string(),
        Shape::ObjectRef(_) | Shape::ObjectMut(_) => "{ let v = v.clone(); sapling_object!(v) }".to_string(),
        Shape::Named(_) => GIVEN_NAMED.to_string(),
        Shape::NamedRef(_) | Shape::NamedMut(_) => format!("{{ let v = v.clone(); {GIVEN_NAMED} }}"),
        Shape::Number(_) | Shape::Whole(_) | Shape::Truth | Shape::Text => "IntoAbi::into_abi(v)".to_string(),
        Shape::TextRef => "IntoAbi::into_abi(v.to_string())".to_string(),
        Shape::Path | Shape::PathRef => "IntoAbi::into_abi(v.display().to_string())".to_string(),
        Shape::List(inner) | Shape::Array(inner, _) | Shape::Maybe(inner) => format!("acord_seq_abi(v.into_iter().map(|v| {}).collect())", given_shape(inner)),
        Shape::ListRef(inner) | Shape::ArrayRef(inner, _) => format!("acord_seq_abi(v.iter().map(|v| {{ let v = v.clone(); {} }}).collect())", given_shape(inner)),
        Shape::TextListRef => "acord_seq_abi(v.iter().map(|v| IntoAbi::into_abi(v.to_string())).collect())".to_string(),
        Shape::Tuple(items) => {
            let bound: String = (0..items.len()).map(|i| format!("t{i}, ")).collect();
            let given: Vec<String> = items.iter().enumerate().map(|(i, item)| format!("{{ let v = t{i}; {} }}", given_shape(item))).collect();
            format!("{{ let ({bound}) = v; acord_seq_abi(vec![{}]) }}", given.join(", "))
        }
    }
}

fn field_shape_carried(shape: &Shape) -> bool {
    match shape {
        Shape::Number(_) | Shape::Whole(_) | Shape::Truth | Shape::Text | Shape::Path | Shape::Named(_) => true,
        Shape::List(inner) | Shape::Maybe(inner) | Shape::Array(inner, _) => field_shape_carried(inner),
        Shape::Tuple(items) => items.iter().all(field_shape_carried),
        _ => false,
    }
}

pub fn fields_read(text: &str) -> BTreeSet<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = BTreeSet::new();
    let mut at = 0;
    while at < chars.len() {
        match chars[at] {
            '"' => {
                at += 1;
                while at < chars.len() && chars[at] != '"' {
                    at += if chars[at] == '\\' { 2 } else { 1 };
                }
                at += 1;
            }
            '.' if chars.get(at + 1).is_some_and(|c| c.is_alphabetic() || *c == '_') && !(at > 0 && chars[at - 1].is_ascii_digit()) => {
                let start = at + 1;
                let mut end = start;
                while end < chars.len() && (chars[end].is_alphanumeric() || chars[end] == '_') {
                    end += 1;
                }
                let mut next = end;
                while next < chars.len() && chars[next] == ' ' {
                    next += 1;
                }
                if chars.get(next) != Some(&'(') {
                    out.insert(chars[start..end].iter().collect());
                }
                at = end;
            }
            _ => at += 1,
        }
    }
    out
}

pub const FIELDS_MODULE: &str = "__sapling_fields";

pub fn field_readers(crate_root: &Path, wanted: &BTreeSet<String>) -> Result<Vec<(PathBuf, String)>, String> {
    let mut out = Vec::new();
    if wanted.is_empty() {
        return Ok(out);
    }
    let mut stack = vec![crate_root.join("src")];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let parsed = parsed_file(&path)?;
            let impls: String = parsed.items.iter().filter_map(|item| reader_for(item, wanted, &Owned::Beside)).collect();
            if !impls.is_empty() {
                out.push((
                    path,
                    format!("\n#[doc(hidden)]\n#[allow(dead_code, unused_imports, clippy::all)]\nmod {FIELDS_MODULE} {{\n    use super::*;\n    use crate::{ABI_MODULE}::*;\n{impls}}}\n"),
                ));
            }
        }
    }
    Ok(out)
}

enum Owned {
    Beside,
    Public(String),
}

impl Owned {
    fn module(&self) -> &str {
        match self {
            Owned::Beside => "super",
            Owned::Public(module) => module,
        }
    }

    fn named(&self, ident: &syn::Ident) -> String {
        match self {
            Owned::Beside => format!("super::{ident}"),
            Owned::Public(module) => format!("{module}::{ident}"),
        }
    }

    fn reaches(&self, field: &syn::Field) -> bool {
        matches!(self, Owned::Beside) || matches!(field.vis, syn::Visibility::Public(_))
    }
}

fn reader_for(item: &syn::Item, wanted: &BTreeSet<String>, owned: &Owned) -> Option<String> {
    if let syn::Item::Enum(en) = item {
        return variant_reader_for(en, wanted, owned);
    }
    let syn::Item::Struct(st) = item else { return None };
    if st.generics.params.iter().next().is_some() {
        return None;
    }
    let syn::Fields::Named(named) = &st.fields else { return None };
    let arms: String = named
        .named
        .iter()
        .filter(|f| owned.reaches(f))
        .filter_map(|f| Some((f.ident.as_ref()?.to_string(), shape(&f.ty, None).ok()?)))
        .filter(|(name, shape)| wanted.contains(name) && field_shape_carried(shape))
        .map(|(name, shape)| format!("            \"{name}\" => {{\n                let v = (&AcordCloneProbe(&self.{name})).cloned()?;\n                Some({})\n            }}\n", given_shape(&shape)))
        .collect();
    if arms.is_empty() {
        return None;
    }
    Some(format!(
        "\n    impl AcordFieldsOf for {} {{\n        fn field(&self, name: &str) -> Option<Abi> {{\n            match name {{\n{arms}                _ => None,\n            }}\n        }}\n    }}\n",
        owned.named(&st.ident)
    ))
}

pub fn dependency_field_readers(crate_root: &Path, plot: &Path, wanted: &BTreeSet<String>) -> Result<String, String> {
    if wanted.is_empty() {
        return Ok(String::new());
    }
    let plot = plot.canonicalize().map_err(|e| format!("{}: {e}", plot.display()))?;
    let own = crate_root.canonicalize().map_err(|e| format!("{}: {e}", crate_root.display()))?;
    let mut out = String::new();
    for (name, root) in dependency_roots(crate_root)? {
        let root = root.canonicalize().map_err(|e| format!("{}: {e}", root.display()))?;
        if root == own || !root.starts_with(&plot) {
            continue;
        }
        let there = Place::of(&root.join("src").join("lib.rs"))?;
        let exported = exported(&there)?;
        let mut stack = vec![root.join("src")];
        while let Some(dir) = stack.pop() {
            let entries = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            entries.sort();
            for path in entries {
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                    continue;
                }
                let parsed = parsed_file(&path)?;
                let Some(module) = crate::sandbox::module_of(&root, &path.display().to_string()) else { continue };
                let module: Vec<String> = module.split("::").filter(|m| !m.is_empty()).map(str::to_string).collect();
                for item in &parsed.items {
                    let (ident, public) = match item {
                        syn::Item::Struct(st) => (&st.ident, matches!(st.vis, syn::Visibility::Public(_))),
                        syn::Item::Enum(en) => (&en.ident, matches!(en.vis, syn::Visibility::Public(_))),
                        _ => continue,
                    };
                    let Some(public_path) = exported.path_of(&module, &ident.to_string()).filter(|_| public) else { continue };
                    let owned = Owned::Public(std::iter::once(name.clone()).chain(public_path[..public_path.len() - 1].iter().cloned()).collect::<Vec<_>>().join("::"));
                    out.extend(reader_for(item, wanted, &owned).map(|reader| reader.replace(&format!("{}::{}", owned.module(), ident), &format!("{}::{}", owned.module(), public_path[public_path.len() - 1]))));
                }
            }
        }
    }
    Ok(out)
}

struct Exported {
    modules: BTreeSet<Vec<String>>,
    renamed: BTreeMap<Vec<String>, Vec<String>>,
    globbed: BTreeMap<Vec<String>, Vec<String>>,
}

impl Exported {
    fn path_of(&self, module: &[String], ident: &str) -> Option<Vec<String>> {
        let defined: Vec<String> = module.iter().cloned().chain(std::iter::once(ident.to_string())).collect();
        if self.modules.contains(module) {
            return Some(defined);
        }
        if let Some(public) = self.renamed.get(&defined) {
            return Some(public.clone());
        }
        self.globbed.get(module).map(|public| public.iter().cloned().chain(std::iter::once(ident.to_string())).collect())
    }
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

fn exported(place: &Place) -> Result<Exported, String> {
    let mut modules = BTreeSet::new();
    let mut renamed = BTreeMap::new();
    let mut globbed = BTreeMap::new();
    let mut pending = vec![Vec::<String>::new()];
    while let Some(module) = pending.pop() {
        let Some(file) = place.file_for(&module) else { continue };
        let parsed = parsed_file(&file)?;
        modules.insert(module.clone());
        for item in &parsed.items {
            match item {
                syn::Item::Mod(m) if matches!(m.vis, syn::Visibility::Public(_)) => {
                    pending.push(module.iter().cloned().chain(std::iter::once(m.ident.to_string())).collect());
                }
                syn::Item::Use(used) if matches!(used.vis, syn::Visibility::Public(_)) => {
                    let mut paths = Vec::new();
                    flatten_use(&used.tree, Vec::new(), &mut paths);
                    for (path, bound) in paths {
                        let public: Vec<String> = module.iter().cloned().chain(std::iter::once(bound)).collect();
                        renamed.entry(resolved_use(&path, &module)).or_insert(public);
                    }
                    let mut globs = Vec::new();
                    globs_of(&used.tree, Vec::new(), &mut globs);
                    for glob in globs {
                        globbed.entry(resolved_use(&glob, &module)).or_insert(module.clone());
                    }
                }
                _ => {}
            }
        }
    }
    Ok(Exported { modules, renamed, globbed })
}

fn variant_reader_for(en: &syn::ItemEnum, wanted: &BTreeSet<String>, owned: &Owned) -> Option<String> {
    if en.generics.params.iter().next().is_some() {
        return None;
    }
    let mut arms = String::new();
    for variant in &en.variants {
        let syn::Fields::Named(named) = &variant.fields else { continue };
        for field in &named.named {
            let Some(name) = field.ident.as_ref().map(|i| i.to_string()) else { continue };
            let Ok(shape) = shape(&field.ty, None) else { continue };
            if !wanted.contains(&name) || !field_shape_carried(&shape) {
                continue;
            }
            arms.push_str(&format!(
                "                (\"{name}\", {}::{} {{ {name}: v, .. }}) => {{\n                    let v = (&AcordCloneProbe(v)).cloned()?;\n                    Some({})\n                }}\n",
                owned.named(&en.ident),
                variant.ident,
                given_shape(&shape)
            ));
        }
    }
    if arms.is_empty() {
        return None;
    }
    Some(format!(
        "\n    impl AcordFieldsOf for {} {{\n        fn field(&self, name: &str) -> Option<Abi> {{\n            match (name, self) {{\n{arms}                _ => None,\n            }}\n        }}\n    }}\n",
        owned.named(&en.ident)
    ))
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

struct Held;

impl syn::visit_mut::VisitMut for Held {
    fn visit_lifetime_mut(&mut self, lifetime: &mut syn::Lifetime) {
        if lifetime.ident != "_" {
            lifetime.ident = syn::Ident::new("static", lifetime.ident.span());
        }
    }
}

fn held_as(ty: &syn::Type) -> syn::Type {
    let mut ty = ty.clone();
    syn::visit_mut::VisitMut::visit_type_mut(&mut Held, &mut ty);
    ty
}

fn substituted(ty: &syn::Type, map: &std::collections::HashMap<String, syn::Type>) -> syn::Type {
    let mut ty = ty.clone();
    syn::visit_mut::VisitMut::visit_type_mut(&mut Substituting(map), &mut ty);
    ty
}

struct Foreign {
    crate_name: String,
    module: Vec<String>,
    source: syn::File,
    place: Place,
    exported: Exported,
}

fn foreign_of(found: &Found, place: &Place) -> Result<Option<Foreign>, String> {
    let Some(file) = &found.file else { return Ok(None) };
    if file.starts_with(place.crate_root.join("src")) {
        return Ok(None);
    }
    let called = split_path(found.call.trim_start_matches('<'));
    let crate_name = called.first().cloned().ok_or_else(|| format!("`{}` names no crate", found.call))?;
    let there = Place::of(file)?;
    let root = there.file_for(&[]).ok_or_else(|| format!("{} has no src/lib.rs or src/main.rs", there.crate_root.display()))?;
    let exported = exported(&Place::of(&root)?)?;
    Ok(Some(Foreign { crate_name, module: there.module.clone(), source: parsed_file(file)?, place: there, exported }))
}

impl Foreign {
    fn defined_here(&self, name: &str) -> bool {
        self.source.items.iter().any(|item| match item {
            syn::Item::Struct(it) => it.ident == name,
            syn::Item::Enum(it) => it.ident == name,
            syn::Item::Type(it) => it.ident == name,
            syn::Item::Union(it) => it.ident == name,
            syn::Item::Trait(it) => it.ident == name,
            _ => false,
        })
    }

    fn absolute(&self, segments: &[String]) -> Option<Vec<String>> {
        let first = segments.first()?;
        match first.as_str() {
            "crate" | "self" | "super" => return Some(resolved_use(segments, &self.module)),
            _ => {}
        }
        if let Some(used) = imported_path(first, &self.source) {
            let child: Vec<String> = self.module.iter().cloned().chain(used.first().cloned()).collect();
            let within = matches!(used.first().map(String::as_str), Some("crate" | "self" | "super")) || self.place.file_for(&child).is_some();
            return within.then(|| resolved_use(&used, &self.module).into_iter().chain(segments[1..].iter().cloned()).collect());
        }
        self.defined_here(first).then(|| self.module.iter().cloned().chain(segments.iter().cloned()).collect())
    }

    fn public(&self, segments: &[String]) -> Option<Vec<String>> {
        let absolute = self.absolute(segments)?;
        let (name, module) = absolute.split_last()?;
        let public = self.exported.path_of(module, name).unwrap_or_else(|| absolute.clone());
        Some(std::iter::once(self.crate_name.clone()).chain(public).collect())
    }
}

struct Qualifying<'f> {
    foreign: &'f Foreign,
    generic: &'f BTreeSet<String>,
}

impl syn::visit_mut::VisitMut for Qualifying<'_> {
    fn visit_type_path_mut(&mut self, p: &mut syn::TypePath) {
        let segments: Vec<String> = p.path.segments.iter().map(|s| s.ident.to_string()).collect();
        let generic = segments.len() == 1 && self.generic.contains(&segments[0]);
        if p.qself.is_none()
            && p.path.leading_colon.is_none()
            && !generic
            && let Some(public) = self.foreign.public(&segments)
        {
            let arguments = p.path.segments.last().map(|s| s.arguments.clone()).unwrap_or(syn::PathArguments::None);
            let mut path: syn::Path = syn::parse_str(&public.join("::")).expect("a public path is made of identifiers");
            if let Some(last) = path.segments.last_mut() {
                last.arguments = arguments;
            }
            p.path = path;
        }
        syn::visit_mut::visit_type_path_mut(self, p);
    }
}

fn qualified(ty: &syn::Type, foreign: Option<&Foreign>, generic: &BTreeSet<String>) -> syn::Type {
    let mut ty = ty.clone();
    if let Some(foreign) = foreign {
        syn::visit_mut::VisitMut::visit_type_mut(&mut Qualifying { foreign, generic }, &mut ty);
    }
    ty
}

fn wrapper(symbol: &str, found: &Found, foreign: Option<&Foreign>) -> Result<String, String> {
    let sig = &found.signature;
    let mut map = std::collections::HashMap::new();
    let fn_params: Vec<String> = sig.generics.type_params().map(|p| p.ident.to_string()).collect();
    let owner = found.named.rsplit_once("::").map(|(owner, _)| owner.to_string()).unwrap_or_default();
    substitution(&fn_params, &found.fn_args, &found.named, &mut map)?;
    substitution(&found.impl_params, &found.owner_args, &owner, &mut map)?;
    let generic: BTreeSet<String> = fn_params.iter().chain(&found.impl_params).cloned().collect();
    let typed = |ty: &syn::Type| substituted(&qualified(ty, foreign, &generic), &map);
    if sig.generics.const_params().next().is_some() {
        return Err("takes a const parameter, and a test cannot name one yet".to_string());
    }
    let mut pre = String::new();
    let mut post = String::new();
    let mut passed = Vec::new();
    let mut tags = Vec::new();
    let mut shapes = Vec::new();
    let self_text = |held: bool| {
        found.self_type.as_deref().map(|own| {
            syn::parse_str::<syn::Type>(own)
                .map(|ty| match held {
                    true => held_as(&typed(&ty)),
                    false => typed(&ty),
                })
                .map(|ty| ty.to_token_stream().to_string())
                .unwrap_or_else(|_| own.to_string())
        })
    };
    let self_held = self_text(true);
    let self_returned = self_text(false);
    let self_type = self_held.as_deref();
    for (i, input) in sig.inputs.iter().enumerate() {
        let shape = match input {
            syn::FnArg::Receiver(r) => match (&r.reference, r.mutability) {
                (Some(_), Some(_)) => Shape::ObjectMut(self_type.unwrap_or("Self").to_string()),
                (Some(_), None) => Shape::ObjectRef(self_type.unwrap_or("Self").to_string()),
                (None, _) => Shape::Object(self_type.unwrap_or("Self").to_string()),
            },
            syn::FnArg::Typed(t) => shape(&held_as(&typed(&t.ty)), self_type)?,
        };
        tags.push(tag_of(&shape));
        let (binding, pass, restored) = staged(&shape, i);
        pre.push_str(&binding);
        post.push_str(&restored);
        passed.push(pass);
        shapes.push(shape);
    }
    let arity = sig.inputs.len();
    let call = &found.call;
    let unsafe_call = sig.unsafety.is_some();
    let invoked = match (found.value, unsafe_call) {
        (true, _) => call.clone(),
        (false, true) => format!("unsafe {{ {call}({}) }}", passed.join(", ")),
        (false, false) => format!("{call}({})", passed.join(", ")),
    };
    let output = match &sig.output {
        syn::ReturnType::Type(arrow, ty) => syn::ReturnType::Type(*arrow, Box::new(typed(ty))),
        none => none.clone(),
    };
    let self_type = self_returned.as_deref();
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
        "\n    #[unsafe(no_mangle)]\n    pub extern \"C\" fn {symbol}(out: *mut Abi, args: *const Abi, n: usize) {{\n        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Abi, String> {{\n        let s: &[Abi] = if n == 0 {{ &[] }} else {{ unsafe {{ std::slice::from_raw_parts(args, n) }} }};\n        if s.len() != {arity} {{\n            return Err(format!(\"`{call}` takes {arity} argument{plural}, and was given {{}}\", s.len()));\n        }}\n{pre}        let r = {invoked};\n{post}{ret}        }}))\n        .unwrap_or_else(|p| Err(acord_panic_text(p)))\n        .unwrap_or_else(acord_err_abi);\n        unsafe {{ std::ptr::write(out, r); }}\n    }}\n",
        plural = if arity == 1 { "" } else { "s" },
        ret = returned(&output, self_type)?,
    ))
}

pub const PRELUDE_EXPORTS: [&str; 6] = ["acord__obj_typename", "acord__obj_debug", "acord__obj_field", "acord__obj_reset", "acord__call_reset", "acord__strbuf_reset"];

pub fn exported_for(crate_name: &str, export: &str) -> String {
    format!("acord__{crate_name}__{}", export.strip_prefix("acord__").unwrap_or(export))
}

pub fn without_std(crate_root: &str) -> bool {
    crate_root.lines().any(|line| line.trim() == "#![no_std]")
}

const STD_FOR_NO_STD: &str = "\n#[macro_use]\nextern crate std;\n";
const STD_PRELUDE: &str = "pub use std::prelude::rust_2021::*;\n";

pub fn abi_module(crate_name: &str, readers: &str, no_std: bool) -> String {
    let mut prelude = acord_scion::crate_shim::ABI_PRELUDE
        .replace("#![allow(dead_code)]", "")
        .replace("\nfn ", "\npub fn ");
    for export in PRELUDE_EXPORTS {
        prelude = prelude.replace(
            &format!("#[no_mangle]\npub extern \"C\" fn {export}("),
            &format!("#[unsafe(export_name = \"{}\")]\npub extern \"C\" fn {export}(", exported_for(crate_name, export)),
        );
    }
    let prelude = prelude.replace("#[no_mangle]", "#[unsafe(no_mangle)]");
    let (root, std_prelude) = match no_std {
        true => (STD_FOR_NO_STD, STD_PRELUDE),
        false => ("", ""),
    };
    format!(
        "{root}\n#[doc(hidden)]\n#[allow(dead_code, unused_imports, unused_variables, non_snake_case, clippy::all)]\npub mod {ABI_MODULE} {{\n{std_prelude}{prelude}\n{SAPLING_HELPERS}\n{readers}\n}}\n"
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

pub trait SaplingValue: Sized {
    const TAG: u16;
    fn taken(a: &Abi) -> Result<Self, String>;
    fn given(self) -> Abi;
}

impl SaplingValue for f64 {
    const TAG: u16 = 1;
    fn taken(a: &Abi) -> Result<f64, String> { sapling_number(a) }
    fn given(self) -> Abi { IntoAbi::into_abi(self) }
}

impl SaplingValue for f32 {
    const TAG: u16 = 1;
    fn taken(a: &Abi) -> Result<f32, String> { Ok(sapling_number(a)? as f32) }
    fn given(self) -> Abi { IntoAbi::into_abi(self) }
}

macro_rules! sapling_whole_value {
    ($($t:ty),*) => {
        $(
            impl SaplingValue for $t {
                const TAG: u16 = 1;
                fn taken(a: &Abi) -> Result<$t, String> { sapling_whole(a) }
                fn given(self) -> Abi { IntoAbi::into_abi(self) }
            }
        )*
    };
}
sapling_whole_value!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);

impl SaplingValue for bool {
    const TAG: u16 = 2;
    fn taken(a: &Abi) -> Result<bool, String> { sapling_truth(a) }
    fn given(self) -> Abi { IntoAbi::into_abi(self) }
}

impl SaplingValue for String {
    const TAG: u16 = 3;
    fn taken(a: &Abi) -> Result<String, String> { sapling_text(a) }
    fn given(self) -> Abi { IntoAbi::into_abi(self) }
}

impl SaplingValue for std::path::PathBuf {
    const TAG: u16 = 3;
    fn taken(a: &Abi) -> Result<std::path::PathBuf, String> { Ok(std::path::PathBuf::from(sapling_text(a)?)) }
    fn given(self) -> Abi { IntoAbi::into_abi(self.display().to_string()) }
}

impl SaplingValue for () {
    const TAG: u16 = 6;
    fn taken(_: &Abi) -> Result<(), String> { Ok(()) }
    fn given(self) -> Abi { Abi::unit() }
}

impl<T: SaplingValue> SaplingValue for Vec<T> {
    const TAG: u16 = 7 | ((T::TAG & 0xff) << 8);
    fn taken(a: &Abi) -> Result<Vec<T>, String> { sapling_items(a)?.iter().map(T::taken).collect() }
    fn given(self) -> Abi { acord_seq_abi(self.into_iter().map(T::given).collect()) }
}

impl<T: SaplingValue, const N: usize> SaplingValue for [T; N] {
    const TAG: u16 = 7 | ((T::TAG & 0xff) << 8) | 0x2000;
    fn taken(a: &Abi) -> Result<[T; N], String> {
        let items = sapling_items(a)?.iter().map(T::taken).collect::<Result<Vec<T>, String>>()?;
        <[T; N]>::try_from(items).map_err(|items: Vec<T>| format!("takes {N} items, and was given {}", items.len()))
    }
    fn given(self) -> Abi { acord_seq_abi(self.into_iter().map(T::given).collect()) }
}

impl<T: SaplingValue> SaplingValue for Option<T> {
    const TAG: u16 = 7 | ((T::TAG & 0xff) << 8);
    fn taken(a: &Abi) -> Result<Option<T>, String> { sapling_items(a)?.first().map(T::taken).transpose() }
    fn given(self) -> Abi { acord_seq_abi(self.into_iter().map(T::given).collect()) }
}

macro_rules! sapling_tuple_value {
    ($count:literal; $($item:ident $at:tt),+) => {
        impl<$($item: SaplingValue),+> SaplingValue for ($($item,)+) {
            const TAG: u16 = 7;
            fn taken(a: &Abi) -> Result<Self, String> {
                let items = sapling_items(a)?;
                if items.len() != $count {
                    return Err(format!("takes {} items, and was given {}", $count, items.len()));
                }
                Ok(($($item::taken(&items[$at])?,)+))
            }
            fn given(self) -> Abi { acord_seq_abi(vec![$(self.$at.given()),+]) }
        }
    };
}
sapling_tuple_value!(1; A 0);
sapling_tuple_value!(2; A 0, B 1);
sapling_tuple_value!(3; A 0, B 1, C 2);
sapling_tuple_value!(4; A 0, B 1, C 2, D 3);
sapling_tuple_value!(5; A 0, B 1, C 2, D 3, E 4);
sapling_tuple_value!(6; A 0, B 1, C 2, D 3, E 4, F 5);

pub struct SaplingAs<T>(std::marker::PhantomData<T>);

pub fn sapling_as<T>() -> SaplingAs<T> {
    SaplingAs(std::marker::PhantomData)
}

pub fn sapling_as_of<T>(_: &T) -> SaplingAs<T> {
    SaplingAs(std::marker::PhantomData)
}

pub trait SaplingAsValue<T> {
    fn tag(&self) -> u16;
    fn value(&self, a: &Abi) -> Option<Result<T, String>>;
    fn give(&self, v: T) -> Result<Abi, T>;
}

impl<T: SaplingValue> SaplingAsValue<T> for SaplingAs<T> {
    fn tag(&self) -> u16 { T::TAG }
    fn value(&self, a: &Abi) -> Option<Result<T, String>> { Some(T::taken(a)) }
    fn give(&self, v: T) -> Result<Abi, T> { Ok(v.given()) }
}

pub trait SaplingAsObject<T> {
    fn tag(&self) -> u16;
    fn value(&self, a: &Abi) -> Option<Result<T, String>>;
    fn give(&self, v: T) -> Result<Abi, T>;
}

impl<T> SaplingAsObject<T> for &SaplingAs<T> {
    fn tag(&self) -> u16 { 4 }
    fn value(&self, _: &Abi) -> Option<Result<T, String>> { None }
    fn give(&self, v: T) -> Result<Abi, T> { Err(v) }
}

pub fn sapling_object_held<T: 'static>(v: T, shower: Option<AcordShower>, fields: Option<AcordFields>) -> Abi {
    Abi::handle(acord_obj_store_shown(Box::new(v), std::any::type_name::<T>(), shower, fields))
}

macro_rules! sapling_object {
    ($v:expr) => {{
        let v = $v;
        let shower = (&acord_debug_probe_of(&v)).shower();
        let fields = (&acord_fields_probe_of(&v)).fields();
        sapling_object_held(v, shower, fields)
    }};
}
pub(crate) use sapling_object;
"#;
