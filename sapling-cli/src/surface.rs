use std::collections::{HashMap, HashSet};

use tree_sitter::{Node, Parser};

pub const DEBT_SCALE: f64 = 10.0 / 177.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Visibility {
    File,
    Crate,
    Public,
}

impl Visibility {
    pub fn baseline(self) -> f64 {
        match self {
            Visibility::File => 0.0,
            Visibility::Crate => 1.0,
            Visibility::Public => 25.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    pub owner: Option<String>,
    pub module: String,
    pub owner_module: Option<String>,
    pub visibility: Visibility,
    pub params: usize,
    pub type_params: usize,
    pub takes_mut: bool,
    pub is_unsafe: bool,
    pub fallible: bool,
    pub signature: Signature,
    pub room_after: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Signature {
    pub args: Vec<(String, String)>,
    pub receiver: Option<String>,
    pub returns: Option<String>,
}

impl Item {
    pub fn key(&self) -> String {
        match &self.owner {
            Some(o) => format!("{o}::{}", self.name),
            None => format!("{}#{}", self.module, self.name),
        }
    }

    pub fn shape(&self) -> f64 {
        1.0 + self.params as f64 + 2.0 * self.type_params as f64
    }

    pub fn consequence(&self) -> f64 {
        let mut c = 1.0;
        if self.takes_mut {
            c *= 2.0;
        }
        if self.is_unsafe {
            c *= 3.0;
        }
        if self.fallible {
            c *= 1.5;
        }
        c
    }

    pub fn debt(&self, call_sites: usize, calling_modules: usize) -> f64 {
        let reach = calling_modules.max(1) as f64;
        let baseline = self.visibility.baseline();
        reach * (baseline + call_sites as f64) * self.shape() * self.consequence() * DEBT_SCALE
    }
}

#[derive(Clone, Debug)]
pub struct CallSite {
    pub caller: Option<String>,
    pub callee: String,
    pub receiver: Option<String>,
    pub through_path: bool,
    pub enclosing_owner: Option<String>,
    pub module: String,
}

#[derive(Default)]
pub struct Reach {
    pub sites: usize,
    pub modules: HashSet<String>,
}

pub struct Surface {
    pub items: Vec<Item>,
    pub calls: Vec<CallSite>,
    pub types: HashSet<String>,
    pub declared: HashMap<String, Vec<String>>,
    pub bindings: HashMap<(String, String), String>,
    pub free_elsewhere: HashMap<String, String>,
    pub field_types: HashMap<(String, String), String>,
}

pub fn nearest(from: &str, files: &[String]) -> Option<String> {
    let shared = |file: &str| {
        let dir = |f: &str| std::path::Path::new(f).parent().map(|p| p.components().map(|c| c.as_os_str().to_owned()).collect::<Vec<_>>()).unwrap_or_default();
        dir(from).iter().zip(dir(file).iter()).take_while(|(a, b)| a == b).count()
    };
    let deepest = files.iter().map(|f| shared(f)).max()?;
    match files.iter().filter(|f| shared(f) == deepest).collect::<Vec<_>>().as_slice() {
        [only] => Some((*only).clone()),
        _ => None,
    }
}

#[sapling::seed(surface::nearest)]
fn a_type_declared_twice_is_taken_from_the_declaration_nearest_the_impl() -> Result<(), String> {
    nearest_of(&["/c/src/markup/style.rs", "/c/src/interp/parse/mod.rs"], Some("/c/src/interp/parse/mod.rs"))
}

#[sapling::breaks(a_type_declared_twice_is_taken_from_the_declaration_nearest_the_impl)]
fn two_declarations_equally_near_the_impl_name_neither() -> Result<(), String> {
    nearest_of(&["/c/src/interp/parse/mod.rs", "/c/src/interp/parse/other.rs"], Some("/c/src/interp/parse/mod.rs"))
}

fn nearest_of(files: &[&str], wanted: Option<&str>) -> Result<(), String> {
    let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
    let got = nearest("/c/src/interp/parse/expr.rs", &files);
    match got.as_deref() == wanted {
        true => Ok(()),
        false => Err(format!("nearest to parse/expr.rs among {files:?}: got {got:?}, wanted {wanted:?}")),
    }
}

impl Surface {
    pub fn scan(files: &[crate::SourceFile]) -> Result<Surface, String> {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .map_err(|e| format!("rust grammar: {e}"))?;

        let mut s = Surface {
            items: Vec::new(),
            calls: Vec::new(),
            types: HashSet::new(),
            declared: HashMap::new(),
            bindings: HashMap::new(),
            free_elsewhere: HashMap::new(),
            field_types: HashMap::new(),
        };
        for f in files {
            let (module, src) = (&f.module, &f.text);
            let tree = parser
                .parse(src, None)
                .ok_or_else(|| format!("{module}: parse produced no tree"))?;
            let mut walk = Walk {
                src: src.as_bytes(),
                module,
                owner: Vec::new(),
                within: Vec::new(),
                room_after: 0,
                publishable: f.publishable,
            };
            walk.node(tree.root_node(), &mut s);
        }
        for item in s.items.iter_mut() {
            let declared = item.owner.as_ref().and_then(|o| s.declared.get(o));
            item.owner_module = declared.and_then(|files| nearest(&item.module, files));
        }
        let mut seen: HashMap<String, Vec<String>> = HashMap::new();
        for i in s.items.iter().filter(|i| i.owner.is_none()) {
            seen.entry(i.name.clone()).or_default().push(i.key());
        }
        s.free_elsewhere = seen
            .into_iter()
            .filter(|(_, keys)| keys.len() == 1)
            .map(|(name, keys)| (name, keys[0].clone()))
            .collect();
        Ok(s)
    }

    fn resolve(&self, c: &CallSite, owned: &HashMap<String, ()>) -> Option<String> {
        let bare = c.callee.clone();
        match c.receiver.as_deref() {
            None => {
                let local = format!("{}#{bare}", c.module);
                if owned.contains_key(&local) {
                    return Some(local);
                }
                self.free_elsewhere.get(&bare).cloned()
            }
            Some("self") | Some("Self") => {
                let owner = c.enclosing_owner.as_ref()?;
                let key = format!("{owner}::{bare}");
                owned.contains_key(&key).then_some(key)
            }
            Some(recv) if recv.starts_with("self.") => {
                let owner = c.enclosing_owner.as_ref()?;
                let field = recv.trim_start_matches("self.");
                let ty = self.field_types.get(&(owner.clone(), field.to_string()))?;
                let key = format!("{ty}::{bare}");
                owned.contains_key(&key).then_some(key)
            }
            Some(recv) => {
                if self.types.contains(recv) {
                    let key = format!("{recv}::{bare}");
                    return owned.contains_key(&key).then_some(key);
                }
                if c.through_path && names_a_module(recv) {
                    return self.free_elsewhere.get(&bare).cloned();
                }
                let ty = self.bindings.get(&(c.module.clone(), recv.to_string()))?;
                let key = format!("{ty}::{bare}");
                owned.contains_key(&key).then_some(key)
            }
        }
    }

    pub fn calls(&self) -> Vec<(String, String)> {
        let owned: HashMap<String, ()> = self.items.iter().map(|i| (i.key(), ())).collect();
        let mut pairs: Vec<(String, String)> = self
            .calls
            .iter()
            .filter_map(|c| Some((c.caller.clone()?, self.resolve(c, &owned)?)))
            .filter(|(from, to)| from != to)
            .collect();
        pairs.sort();
        pairs.dedup();
        pairs
    }

    pub fn reach(&self) -> HashMap<String, Reach> {
        let owned: HashMap<String, ()> = self.items.iter().map(|i| (i.key(), ())).collect();
        let mut out: HashMap<String, Reach> = HashMap::new();
        for c in &self.calls {
            let Some(key) = self.resolve(c, &owned) else { continue };
            let entry = out.entry(key).or_default();
            entry.sites += 1;
            entry.modules.insert(c.module.clone());
        }
        out
    }

    pub fn total_debt(&self) -> f64 {
        let reach = self.reach();
        self.items
            .iter()
            .map(|i| match reach.get(&i.key()) {
                Some(r) => i.debt(r.sites, r.modules.len()),
                None => i.debt(0, 0),
            })
            .sum()
    }
}

fn names_a_module(path: &str) -> bool {
    path.rsplit("::").next().and_then(|last| last.chars().next()).is_some_and(|c| c.is_ascii_lowercase())
}

struct Walk<'a> {
    src: &'a [u8],
    module: &'a str,
    owner: Vec<String>,
    within: Vec<String>,
    room_after: usize,
    publishable: bool,
}

impl Walk<'_> {
    fn text(&self, n: Node) -> String {
        n.utf8_text(self.src).unwrap_or_default().to_string()
    }

    fn node(&mut self, n: Node, s: &mut Surface) {
        if Self::at_module_level(n) {
            self.room_after = n.end_byte();
        }
        match n.kind() {
            "struct_item" | "enum_item" => {
                if let Some(name) = n.child_by_field_name("name") {
                    let owner = self.text(name);
                    s.types.insert(owner.clone());
                    s.declared.entry(owner.clone()).or_default().push(self.module.to_string());
                    self.fields(n, &owner, s);
                }
            }
            "impl_item" => {
                let owner = n.child_by_field_name("type").map(|t| self.text(t));
                if let Some(o) = &owner {
                    s.types.insert(o.clone());
                }
                self.owner.push(owner.unwrap_or_default());
                self.children(n, s);
                self.owner.pop();
                return;
            }
            "mod_item" if self.is_test_gated(n) => return,
            "function_item" => {
                self.params_as_bindings(n, s);
                let Some(item) = self.function(n) else { return self.children(n, s) };
                self.within.push(item.key());
                s.items.push(item);
                self.children(n, s);
                self.within.pop();
                return;
            }
            "let_declaration" => self.binding(n, s),
            "call_expression" => {
                if let Some(site) = self.call(n) {
                    s.calls.push(site);
                }
            }
            _ => {}
        }
        self.children(n, s);
    }

    fn bare_type(text: &str) -> String {
        text.split('<')
            .next()
            .unwrap_or(text)
            .trim()
            .trim_start_matches('&')
            .trim_start_matches("mut ")
            .trim()
            .rsplit("::")
            .next()
            .unwrap_or(text)
            .to_string()
    }

    fn fields(&self, n: Node, owner: &str, s: &mut Surface) {
        let Some(body) = n.child_by_field_name("body") else { return };
        let mut cursor = body.walk();
        for f in body.children(&mut cursor) {
            if f.kind() != "field_declaration" {
                continue;
            }
            let (Some(name), Some(ty)) =
                (f.child_by_field_name("name"), f.child_by_field_name("type"))
            else {
                continue;
            };
            s.field_types.insert(
                (owner.to_string(), self.text(name)),
                Self::bare_type(&self.text(ty)),
            );
        }
    }

    fn params_as_bindings(&self, n: Node, s: &mut Surface) {
        let Some(params) = n.child_by_field_name("parameters") else { return };
        let mut cursor = params.walk();
        for p in params.children(&mut cursor) {
            if p.kind() != "parameter" {
                continue;
            }
            let (Some(pat), Some(ty)) =
                (p.child_by_field_name("pattern"), p.child_by_field_name("type"))
            else {
                continue;
            };
            if pat.kind() != "identifier" {
                continue;
            }
            s.bindings.insert(
                (self.module.to_string(), self.text(pat)),
                Self::bare_type(&self.text(ty)),
            );
        }
    }

    fn at_module_level(n: Node) -> bool {
        match n.parent() {
            Some(p) if p.kind() == "source_file" => true,
            Some(p) if p.kind() == "declaration_list" => p.parent().is_some_and(|m| m.kind() == "mod_item"),
            _ => false,
        }
    }

    fn signature(&self, n: Node) -> Signature {
        let mut args = Vec::new();
        let mut receiver = None;
        if let Some(params) = n.child_by_field_name("parameters") {
            let mut cursor = params.walk();
            for p in params.children(&mut cursor) {
                match p.kind() {
                    "self_parameter" => receiver = Some(self.text(p)),
                    "parameter" => {
                        let pattern = p.child_by_field_name("pattern").map(|x| self.text(x)).unwrap_or_default();
                        let ty = p.child_by_field_name("type").map(|x| self.text(x)).unwrap_or_default();
                        args.push((pattern, ty));
                    }
                    _ => {}
                }
            }
        }
        let returns = n.child_by_field_name("return_type").map(|r| self.text(r));
        Signature { args, receiver, returns }
    }

    fn is_test_gated(&self, n: Node) -> bool {
        let mut prev = n.prev_sibling();
        while let Some(p) = prev {
            if p.kind() != "attribute_item" {
                return false;
            }
            if self.text(p).replace(' ', "").contains("cfg(test)") {
                return true;
            }
            prev = p.prev_sibling();
        }
        false
    }

    fn children(&mut self, n: Node, s: &mut Surface) {
        let mut cursor = n.walk();
        for child in n.children(&mut cursor) {
            self.node(child, s);
        }
    }

    fn binding(&mut self, n: Node, s: &mut Surface) {
        let Some(pattern) = n.child_by_field_name("pattern") else { return };
        if pattern.kind() != "identifier" {
            return;
        }
        let name = self.text(pattern);
        let declared = n.child_by_field_name("type").map(|t| self.text(t));
        let inferred = n.child_by_field_name("value").and_then(|v| self.constructor_type(v));
        let Some(ty) = declared.or(inferred) else { return };
        let ty = ty.split('<').next().unwrap_or(&ty).trim().trim_start_matches('&').to_string();
        s.bindings.insert((self.module.to_string(), name), ty);
    }

    fn constructor_type(&self, v: Node) -> Option<String> {
        if v.kind() != "call_expression" {
            return None;
        }
        let f = v.child_by_field_name("function")?;
        if f.kind() != "scoped_identifier" {
            return None;
        }
        f.child_by_field_name("path").map(|p| self.text(p))
    }

    fn function(&mut self, n: Node) -> Option<Item> {
        let name = self.text(n.child_by_field_name("name")?);
        let params_node = n.child_by_field_name("parameters")?;
        let params_text = self.text(params_node);
        let mut cursor = params_node.walk();
        let params = params_node
            .children(&mut cursor)
            .filter(|c| c.kind() == "parameter" || c.kind() == "self_parameter")
            .count();
        let type_params = n
            .child_by_field_name("type_parameters")
            .map(|t| {
                let mut c = t.walk();
                t.children(&mut c)
                    .filter(|x| {
                        x.kind() == "type_identifier" || x.kind() == "constrained_type_parameter"
                    })
                    .count()
            })
            .unwrap_or(0);
        let ret = n.child_by_field_name("return_type").map(|r| self.text(r)).unwrap_or_default();
        let header = self.text(n);
        let header = header.split('{').next().unwrap_or("").to_string();

        let exported_abi = header.contains("extern \"C\"");
        let visibility = if header.contains("pub(crate)") || exported_abi || !self.publishable {
            Visibility::Crate
        } else if header.trim_start().starts_with("pub ") {
            Visibility::Public
        } else {
            Visibility::File
        };

        Some(Item {
            signature: self.signature(n),
            room_after: self.room_after,
            name,
            owner: self.owner.last().cloned().filter(|o| !o.is_empty()),
            module: self.module.to_string(),
            owner_module: None,
            visibility,
            params,
            type_params,
            takes_mut: params_text.contains("&mut"),
            is_unsafe: header.contains("unsafe fn"),
            fallible: ret.contains("Result") || ret.contains("Option"),
        })
    }

    fn call(&mut self, n: Node) -> Option<CallSite> {
        let f = n.child_by_field_name("function")?;
        let (callee, receiver, through_path) = match f.kind() {
            "identifier" => (self.text(f), None, false),
            "field_expression" => {
                let field = self.text(f.child_by_field_name("field")?);
                let recv = f.child_by_field_name("value").map(|v| self.text(v));
                (field, recv, false)
            }
            "scoped_identifier" => {
                let last = self.text(f.child_by_field_name("name")?);
                let base = f.child_by_field_name("path").map(|p| self.text(p));
                (last, base, true)
            }
            _ => return None,
        };
        Some(CallSite {
            caller: self.within.last().cloned(),
            callee,
            receiver,
            through_path,
            enclosing_owner: self.owner.last().cloned().filter(|o| !o.is_empty()),
            module: self.module.to_string(),
        })
    }
}
