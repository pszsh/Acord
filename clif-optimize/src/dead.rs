use rustc_hash::FxHashMap as HashMap;

use super::inline::{Unit, referenced_ids};

pub fn dead(units: &[Unit], roots: &[bool]) -> Vec<bool> {
    let index: HashMap<u32, usize> = units.iter().enumerate().map(|(at, unit)| (unit.id, at)).collect();
    let mut live = roots.to_vec();
    let mut work: Vec<usize> = (0..units.len()).filter(|&at| roots[at]).collect();
    while let Some(at) = work.pop() {
        for id in referenced_ids(&units[at].func) {
            let Some(&next) = index.get(&id) else { continue };
            if !live[next] {
                live[next] = true;
                work.push(next);
            }
        }
    }
    live.into_iter().map(|live| !live).collect()
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::ir::UserFuncName;

    use super::dead;
    use crate::Unit;

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    fn parsed_units(text: &str) -> Vec<Unit> {
        cranelift_reader::parse_functions(text)
            .expect("the test's CLIF parses")
            .into_iter()
            .map(|func| {
                let UserFuncName::User(name) = &func.name else { panic!("a user-named test function") };
                Unit { id: name.index, func, limit: 0, overlaps: crate::Overlaps::default(), no_alias: Vec::new(), shareable: false }
            })
            .collect()
    }

    const CHAIN: &str = "
function u0:10() -> i64 {
    sig0 = () -> i64
    fn0 = colocated u0:11 sig0

block0:
    v0 = call fn0()
    return v0
}

function u0:11() -> i64 {
block0:
    v0 = iconst.i64 7
    return v0
}

function u0:12() -> i64 {
    sig0 = () -> i64
    fn0 = colocated u0:12 sig0

block0:
    v0 = call fn0()
    return v0
}

function u0:13() -> i64 {
    sig0 = () -> i64
    fn0 = colocated u0:10 sig0

block0:
    v0 = func_addr.i64 fn0
    return v0
}
";

    #[test]
    fn a_function_nothing_live_reaches_is_dead() {
        let units = parsed_units(CHAIN);
        is(dead(&units, &[false, false, false, true]), vec![false, false, true, false], "the chain with only u0:13 a root")
            .expect("u0:13 takes u0:10's address and u0:10 calls u0:11, so both live, and u0:12, calling only itself, is dead");

        is(dead(&units, &[false, false, false, false]), vec![true, true, true, true], "the chain with no root")
            .expect("with nothing a root, every function is dead, u0:13 included");
    }

    const TWICE: &str = "
function u0:0(i64) -> i64 {
    sig0 = (i64) -> i64
    fn0 = colocated u0:1 sig0

block0(v0: i64):
    v1 = call fn0(v0)
    v2 = call fn0(v1)
    return v2
}

function u0:1(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 3
    v2 = imul v0, v1
    return v2
}
";

    fn after_inlining(limits: &[usize]) -> Vec<bool> {
        let mut units = parsed_units(TWICE);
        for (unit, &limit) in units.iter_mut().zip(limits) {
            unit.limit = limit;
        }
        let isa = cranelift_native::builder().expect("a host ISA").finish(cranelift_codegen::settings::Flags::new(cranelift_codegen::settings::builder())).expect("the host ISA builds");
        crate::inline_bottom_up(&mut units, &*isa, &mut std::collections::HashMap::new(), crate::Hold::WhileNeeded, &Default::default(), None, &mut |_, _, _| {});
        dead(&units, &[true, false])
    }

    #[test]
    fn a_callee_inlined_into_every_caller_is_dead() {
        is(after_inlining(&[0, crate::CALLEE_LIMIT]), vec![false, true], "u0:1 after both its calls take its body")
            .expect("the root u0:0 no longer calls u0:1, so u0:1 is dead");

        is(after_inlining(&[0, 0]), vec![false, false], "u0:1 when its limit keeps it a call")
            .expect("u0:0 still calls u0:1, so u0:1 lives");
    }
}
