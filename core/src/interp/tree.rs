use serde::{Deserialize, Serialize};

use super::value::{Value, TYPE_TAG};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Role {
    #[default]
    Plain,
    Name,
    Number,
    Good,
    Warning,
    Bad,
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Lead {
    #[default]
    Root,
    Tips,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Act {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub undeclared: bool,
}

impl Act {
    pub fn new(name: impl Into<String>, args: Vec<String>) -> Self {
        Self { name: name.into(), args, undeclared: false }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TreeNode {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<TreeNode>,
    #[serde(default, skip_serializing_if = "is_plain")]
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub folded: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub marked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_click: Option<Act>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_double: Option<Act>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<NodeAction>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeAction {
    pub label: String,
    pub act: Act,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Tree {
    pub nodes: Vec<TreeNode>,
    #[serde(default, skip_serializing_if = "leads_from_root")]
    pub lead: Lead,
}

fn is_plain(role: &Role) -> bool {
    *role == Role::Plain
}

fn is_false(flag: &bool) -> bool {
    !*flag
}

fn leads_from_root(lead: &Lead) -> bool {
    *lead == Lead::Root
}

impl TreeNode {
    pub fn new(label: impl Into<String>) -> Self {
        Self { label: label.into(), ..Self::default() }
    }

    pub fn keyed(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn role(mut self, role: Role) -> Self {
        self.role = role;
        self
    }

    pub fn badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    pub fn folded(mut self) -> Self {
        self.folded = true;
        self
    }

    pub fn marked(mut self) -> Self {
        self.marked = true;
        self
    }

    pub fn with_children(mut self, children: Vec<TreeNode>) -> Self {
        self.children = children;
        self
    }

    pub fn on_click(mut self, act: Act) -> Self {
        self.on_click = Some(act);
        self
    }

    pub fn on_double(mut self, act: Act) -> Self {
        self.on_double = Some(act);
        self
    }

    pub fn linked_to(mut self, links: Vec<usize>) -> Self {
        self.links = links;
        self
    }

    pub fn action(mut self, label: impl Into<String>, act: Act) -> Self {
        self.actions.push(NodeAction { label: label.into(), act });
        self
    }

    fn refuse_undeclared(&mut self, declared: &[&str]) {
        let offered = self.actions.iter_mut().map(|a| &mut a.act);
        for act in [&mut self.on_click, &mut self.on_double].into_iter().flatten().chain(offered) {
            act.undeclared = !declared.contains(&act.name.as_str());
        }
        for child in &mut self.children {
            child.refuse_undeclared(declared);
        }
    }

    pub fn descendants(&self) -> usize {
        self.children.iter().map(|c| 1 + c.descendants()).sum()
    }

    pub fn at_mut(&mut self, path: &[usize]) -> Option<&mut TreeNode> {
        match path.split_first() {
            None => Some(self),
            Some((head, rest)) => self.children.get_mut(*head)?.at_mut(rest),
        }
    }
}

impl Tree {
    pub fn is_diagram(&self) -> bool {
        self.nodes.iter().any(|n| !n.links.is_empty() || !n.actions.is_empty())
    }

    pub fn tiers(&self) -> Vec<Vec<usize>> {
        let n = self.nodes.len();
        let mut feeding: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (from, node) in self.nodes.iter().enumerate() {
            for &to in &node.links {
                if to < n && to != from {
                    feeding[to].push(from);
                }
            }
        }

        let mut tier: Vec<Option<usize>> = vec![None; n];
        let mut visiting = vec![false; n];
        for v in 0..n {
            tier_of(v, &feeding, &mut tier, &mut visiting);
        }

        let deepest = tier.iter().flatten().copied().max().unwrap_or(0);
        let mut tiers: Vec<Vec<usize>> = vec![Vec::new(); if n == 0 { 0 } else { deepest + 1 }];
        for v in 0..n {
            tiers[tier[v].unwrap_or(0)].push(v);
        }

        let mut place = vec![0.0_f32; n];
        for row in tiers.iter_mut() {
            let mut keyed: Vec<(f32, usize)> = row
                .iter()
                .map(|&v| {
                    let from = &feeding[v];
                    let at = match from.is_empty() {
                        true => v as f32,
                        false => from.iter().map(|p| place[*p]).sum::<f32>() / from.len() as f32,
                    };
                    (at, v)
                })
                .collect();
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            *row = keyed.into_iter().map(|(_, v)| v).collect();
            for (i, &v) in row.iter().enumerate() {
                place[v] = i as f32;
            }
        }
        tiers
    }

    pub fn refuse_undeclared(&mut self, declared: &[&str]) {
        for node in &mut self.nodes {
            node.refuse_undeclared(declared);
        }
    }

    pub fn at_mut(&mut self, path: &[usize]) -> Option<&mut TreeNode> {
        let (head, rest) = path.split_first()?;
        self.nodes.get_mut(*head)?.at_mut(rest)
    }
}

fn tier_of(v: usize, feeding: &[Vec<usize>], tier: &mut [Option<usize>], visiting: &mut [bool]) -> usize {
    if let Some(t) = tier[v] {
        return t;
    }
    if visiting[v] {
        return 0;
    }
    visiting[v] = true;
    let t = feeding[v]
        .iter()
        .map(|&p| tier_of(p, feeding, tier, visiting) + 1)
        .max()
        .unwrap_or(0);
    visiting[v] = false;
    tier[v] = Some(t);
    t
}

pub fn shape(v: &Value) -> Tree {
    let nodes = match v {
        Value::Array(items) => items.iter().map(node).collect(),
        other => vec![node(other)],
    };
    Tree { nodes, lead: Lead::Root }
}

fn node(v: &Value) -> TreeNode {
    match v {
        Value::Array(items) => TreeNode::new("[array]")
            .role(Role::Muted)
            .with_children(items.iter().map(node).collect()),
        Value::Struct(map) => {
            let heading = match map.get(TYPE_TAG) {
                Some(Value::Str(name)) => TreeNode::new(name.clone()).role(Role::Name),
                _ => TreeNode::new("{object}").role(Role::Muted),
            };
            heading.with_children(
                map.iter()
                    .filter(|(k, _)| k.as_str() != TYPE_TAG)
                    .map(|(k, field)| node(field).keyed(k.clone()))
                    .collect(),
            )
        }
        Value::Enum { .. } => TreeNode::new(v.display()).role(Role::Name),
        Value::Str(s) => TreeNode::new(format!("\"{s}\"")),
        Value::Number(_) | Value::Big(_) | Value::Spice(..) => {
            TreeNode::new(v.display()).role(Role::Number)
        }
        Value::Void => TreeNode::new("null").role(Role::Muted),
        Value::Error(_) => TreeNode::new(v.display()).role(Role::Bad),
        Value::Bool(_) | Value::Ring(_) | Value::Fn(_) | Value::Extern(_) => {
            TreeNode::new(v.display())
        }
    }
}
