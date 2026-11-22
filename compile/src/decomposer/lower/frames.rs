use std::collections::{HashMap, HashSet};

use acord_core::interp::{Expr, Stmt};

use super::higher::returns_zero;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::decomposer) struct Born {
    pub from: Expr,
    pub to: Expr,
    pub top: bool,
}

impl Born {
    pub fn count(&self) -> Option<i64> {
        let (from, to) = (literal(&self.from)?, literal(&self.to)?);
        (to >= from).then_some(to - from)
    }
}

pub(in crate::decomposer) struct FrameClasses {
    pub births: HashMap<String, Born>,
    pub class_of: HashMap<String, usize>,
}

#[derive(Default)]
struct Seen {
    births: HashMap<String, Vec<Born>>,
    copies: Vec<(String, String)>,
    defined_otherwise: HashSet<String>,
    mentions: HashMap<String, usize>,
    allowed: HashMap<String, usize>,
    in_lambdas: HashSet<String>,
}

pub(in crate::decomposer) fn frame_classes(params: &[String], body: &[Stmt]) -> FrameClasses {
    let mut seen = Seen::default();
    walk(body, true, &mut seen);
    let mut names: Vec<String> = seen.births.keys().cloned().collect();
    names.extend(seen.copies.iter().flat_map(|(a, b)| [a.clone(), b.clone()]));
    names.sort();
    names.dedup();
    let mut root: HashMap<String, String> = names.iter().map(|n| (n.clone(), n.clone())).collect();
    fn find(root: &mut HashMap<String, String>, n: &str) -> String {
        let up = root[n].clone();
        if up == n {
            return up;
        }
        let top = find(root, &up);
        root.insert(n.to_string(), top.clone());
        top
    }
    for (a, b) in &seen.copies {
        let (ra, rb) = (find(&mut root, a), find(&mut root, b));
        if ra != rb {
            root.insert(ra, rb);
        }
    }
    let mut members: HashMap<String, Vec<String>> = HashMap::new();
    for name in &names {
        let top = find(&mut root, name);
        members.entry(top).or_default().push(name.clone());
    }
    let mut out = FrameClasses { births: HashMap::new(), class_of: HashMap::new() };
    let mut groups: Vec<Vec<String>> = members.into_values().collect();
    groups.sort();
    for (id, group) in groups.into_iter().enumerate() {
        let born: Vec<(&String, &Born)> = group.iter().filter_map(|n| seen.births.get(n).map(|ks| (n, ks))).flat_map(|(n, ks)| ks.iter().map(move |k| (n, k))).collect();
        let sound = born.len() == 1
            && group.iter().all(|n| {
                !params.contains(n)
                    && !seen.defined_otherwise.contains(n)
                    && !seen.in_lambdas.contains(n)
                    && seen.mentions.get(n).copied().unwrap_or(0) == seen.allowed.get(n).copied().unwrap_or(0)
            });
        if !sound {
            continue;
        }
        let (name, born) = born[0];
        if born.count().is_none() && !born.top {
            continue;
        }
        out.births.insert(name.clone(), born.clone());
        for member in group {
            out.class_of.insert(member, id);
        }
    }
    out
}

fn literal(e: &Expr) -> Option<i64> {
    match e {
        Expr::Num(n) if n.fract() == 0.0 && n.abs() < 1e15 => Some(*n as i64),
        _ => None,
    }
}

fn birth(e: &Expr, top: bool) -> Option<Born> {
    let Expr::Call(name, args) = e else { return None };
    let [Expr::Call(range, ends), Expr::Lambda(def)] = args.as_slice() else { return None };
    let [from, to] = ends.as_slice() else { return None };
    (name == "map" && range == "range" && returns_zero(def)).then_some(())?;
    Some(Born { from: from.clone(), to: to.clone(), top })
}

fn defines(seen: &mut Seen, name: &str, e: &Expr, top: bool) {
    match (birth(e, top), e) {
        (Some(born), _) => seen.births.entry(name.to_string()).or_default().push(born),
        (None, Expr::Ident(from)) => {
            seen.copies.push((name.to_string(), from.clone()));
            *seen.allowed.entry(from.clone()).or_default() += 1;
        }
        _ => {
            seen.defined_otherwise.insert(name.to_string());
        }
    }
}

fn uses(seen: &mut Seen, e: &Expr) {
    e.visit(&mut |x| counted(seen, x));
}

fn counted(seen: &mut Seen, x: &Expr) {
    match x {
        Expr::Ident(n) => *seen.mentions.entry(n.clone()).or_default() += 1,
        Expr::Index(base, _) => {
            if let Expr::Ident(n) = &**base {
                *seen.allowed.entry(n.clone()).or_default() += 1;
            }
        }
        Expr::Call(name, args) if name == "len" => {
            if let [Expr::Ident(n)] = args.as_slice() {
                *seen.allowed.entry(n.clone()).or_default() += 1;
            }
        }
        Expr::Lambda(def) => {
            for s in &def.body {
                s.visit_exprs(&mut |inner| {
                    if let Expr::Ident(n) = inner {
                        seen.in_lambdas.insert(n.clone());
                    }
                });
            }
        }
        _ => {}
    }
}

fn walk(body: &[Stmt], top: bool, seen: &mut Seen) {
    for s in body {
        match s {
            Stmt::Let(name, _, e) | Stmt::Assign(name, e) => {
                defines(seen, name, e, top);
                uses(seen, e);
            }
            Stmt::ForLoop(var, e, inner) => {
                seen.defined_otherwise.insert(var.clone());
                uses(seen, e);
                walk(inner, false, seen);
            }
            Stmt::While(c, inner) => {
                uses(seen, c);
                walk(inner, false, seen);
            }
            Stmt::IfElse(c, then, other) => {
                uses(seen, c);
                walk(then, false, seen);
                walk(other.as_deref().unwrap_or_default(), false, seen);
            }
            other => other.visit_exprs(&mut |x| counted(seen, x)),
        }
    }
}

fn births_in(source: &str) -> Result<Vec<(String, Option<i64>)>, String> {
    let program = acord_core::interp::parse_program(source).map_err(|e| format!("{source:?}: {e:?}"))?;
    let Some(Stmt::FnDef { params, body, .. }) = program.first() else {
        return Err(format!("{source:?} opens with no function"));
    };
    let names: Vec<String> = params.iter().map(|(name, _)| name.clone()).collect();
    let mut births: Vec<(String, Option<i64>)> = frame_classes(&names, body).births.into_iter().map(|(name, born)| (name, born.count())).collect();
    births.sort();
    Ok(births)
}

fn sixteen_wide(source: &str, what: &str) -> Result<(), String> {
    let got = births_in(source);
    let wanted = Ok(vec![("t".to_string(), Some(16))]);
    match got == wanted {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?}, wanted {wanted:?}")),
    }
}

fn counted_when_lowered(source: &str, what: &str) -> Result<(), String> {
    let got = births_in(source);
    let wanted = Ok(vec![("t".to_string(), None)]);
    match got == wanted {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?}, wanted {wanted:?}")),
    }
}

#[sapling::seed(frame_classes)]
fn a_map_whose_size_is_computed_at_the_top_of_the_function_waits_for_its_count() -> Result<(), String> {
    counted_when_lowered(
        "fn f(w) {\n    let n = w * 4\n    let t = map(range(0, n), |k| 0)\n    t[1] = w\n    return t[1]\n}",
        "t sized w * 4 at the top",
    )
}

#[sapling::breaks(a_map_whose_size_is_computed_at_the_top_of_the_function_waits_for_its_count)]
fn a_map_whose_size_is_computed_inside_a_branch_is_not_a_frame() -> Result<(), String> {
    counted_when_lowered(
        "fn f(w) {\n    let n = w * 4\n    let s = 0\n    if (w > 0) {\n        let t = map(range(0, n), |k| 0)\n        t[1] = w\n        s = t[1]\n    }\n    return s\n}",
        "t sized w * 4 inside an if",
    )
}

#[sapling::seed(frame_classes)]
fn a_fixed_map_read_and_written_only_by_index_lives_in_the_frame() -> Result<(), String> {
    sixteen_wide(
        "fn f(n) {\n    let t = map(range(0, 16), |k| 0)\n    t[3] = n\n    let u = t\n    return u[3] + len(t)\n}",
        "t indexed, copied to u and measured",
    )
}

#[sapling::breaks(a_fixed_map_read_and_written_only_by_index_lives_in_the_frame)]
fn a_fixed_map_handed_to_a_call_does_not_live_in_the_frame() -> Result<(), String> {
    sixteen_wide(
        "fn f(n) {\n    let t = map(range(0, 16), |k| 0)\n    t[3] = n\n    let u = t\n    return keep(u)\n}",
        "t copied to u and u handed to keep",
    )
}
