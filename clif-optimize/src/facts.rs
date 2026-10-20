use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::ir::Function;
use cranelift_codegen::ir::pcc::{Differences, Fact, FactContext, Node};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::{CodegenError, Context};

const ARM: &str = "aarch64-apple-darwin";
const X64: &str = "x86_64-unknown-linux-gnu";
const TARGETS: [&str; 2] = [ARM, X64];

fn functions(text: &str) -> Vec<Function> {
    cranelift_reader::parse_functions(text).expect("the test's CLIF parses")
}

fn isa(target: &str, opt_level: &str, features: &[&str]) -> std::sync::Arc<dyn cranelift_codegen::isa::TargetIsa> {
    let mut flags = settings::builder();
    flags.set("enable_pcc", "true").expect("enable_pcc is a Cranelift setting");
    flags.set("opt_level", opt_level).expect("opt_level is a Cranelift setting");
    let mut builder = cranelift_codegen::isa::lookup_by_name(target).expect("the target's backend is built");
    for feature in features {
        builder.enable(feature).expect("the feature is a setting of the target");
    }
    builder.finish(settings::Flags::new(flags)).expect("the target's ISA builds")
}

fn outcomes_at(target: &str, opt_level: &str, text: &str) -> Vec<String> {
    outcomes_with(target, opt_level, &[], text)
}

fn outcomes_with(target: &str, opt_level: &str, features: &[&str], text: &str) -> Vec<String> {
    let isa = isa(target, opt_level, features);
    functions(text).into_iter().map(|func| outcome(target, &*isa, func)).collect()
}

fn outcome(target: &str, isa: &dyn cranelift_codegen::isa::TargetIsa, func: Function) -> String {
    let mut ctx = Context::for_function(func);
    match ctx.compile(isa, &mut ControlPlane::default()) {
        Ok(_) => "checks".to_string(),
        Err(e) => match e.inner {
            CodegenError::Pcc(refused) => format!("{refused:?}"),
            other => panic!("on {target} a function either checks or its facts are refused, never {other}"),
        },
    }
}

fn outcomes(target: &str, text: &str) -> Vec<String> {
    outcomes_at(target, "none", text)
}

fn verifier_messages(text: &str) -> Vec<Vec<String>> {
    let flags = settings::Flags::new(settings::builder());
    functions(text)
        .iter()
        .map(|func| match cranelift_codegen::verify_function(func, &flags) {
            Ok(()) => Vec::new(),
            Err(errors) => errors.0.into_iter().map(|error| error.message).collect(),
        })
        .collect()
}

const NARROW: u16 = 4;
const WIDE: u16 = 8;

type Span = (u64, u64);

fn spans(width: u16) -> Vec<Span> {
    let top = (1u64 << width) - 1;
    (0..=top).flat_map(|min| (min..=top).map(move |max| (min, max))).collect()
}

fn range(width: u16, (min, max): Span) -> Fact {
    Fact::Range { bit_width: width, min, max }
}

fn holds(fact: &Fact, value: u64) -> bool {
    match fact {
        Fact::Range { min, max, .. } => *min <= value && value <= *max,
        Fact::Conflict => false,
        other => panic!("an operator on ranges answers with a range, never {other:?}"),
    }
}

fn low(value: u64, width: u16) -> u64 {
    value & ((1u64 << width) - 1)
}

#[derive(Debug, PartialEq)]
struct Wrong {
    inputs: Vec<Span>,
    values: Vec<u64>,
    claimed: Fact,
}

fn first_wrong_unary(
    width: u16,
    operator: impl Fn(&Fact) -> Option<Fact>,
    machine: impl Fn(u64) -> u64,
) -> Option<Wrong> {
    for a in spans(width) {
        let Some(claimed) = operator(&range(width, a)) else {
            continue;
        };
        if let Some(x) = (a.0..=a.1).find(|&x| !holds(&claimed, machine(x))) {
            return Some(Wrong { inputs: vec![a], values: vec![x], claimed });
        }
    }
    None
}

fn first_wrong_binary(
    width: u16,
    operator: impl Fn(&Fact, &Fact) -> Option<Fact>,
    machine: impl Fn(u64, u64) -> u64,
) -> Option<Wrong> {
    for a in spans(width) {
        for b in spans(width) {
            let Some(claimed) = operator(&range(width, a), &range(width, b)) else {
                continue;
            };
            for x in a.0..=a.1 {
                if let Some(y) = (b.0..=b.1).find(|&y| !holds(&claimed, machine(x, y))) {
                    return Some(Wrong { inputs: vec![a, b], values: vec![x, y], claimed });
                }
            }
        }
    }
    None
}

fn clamping_add(lhs: &Fact, rhs: &Fact, width: u16) -> Option<Fact> {
    match (lhs, rhs) {
        (Fact::Range { min: a, max: b, .. }, Fact::Range { min: c, max: d, .. }) => Some(Fact::Range {
            bit_width: width,
            min: a + c,
            max: (b + d).min((1u64 << width) - 1),
        }),
        _ => None,
    }
}

const REACH: i64 = 3;

type Bound = (Node, Node, i64);

#[derive(Debug, PartialEq)]
struct WrongAnswer {
    stated: Vec<Bound>,
    asked: Bound,
    answered: bool,
}

fn bounds_from(pool: &[Bound], picks: &[usize]) -> Vec<Bound> {
    picks.iter().map(|&pick| pool[pick]).collect()
}

fn pool(nodes: &[Node]) -> Vec<Bound> {
    let mut pool = Vec::new();
    for &x in nodes {
        for &y in nodes {
            if x != y {
                pool.extend((-REACH..=REACH).map(|c| (x, y, c)));
            }
        }
    }
    pool
}

fn first_wrong_answer(
    registers: u32,
    sets: impl Iterator<Item = Vec<Bound>>,
    holds: impl Fn(&Differences, Node, Node, i64) -> bool,
) -> Option<WrongAnswer> {
    let regs: Vec<Node> = (0..registers).map(Node::Reg).collect();
    let nodes: Vec<Node> = std::iter::once(Node::Zero).chain(regs.iter().copied()).collect();
    let mut assignments: Vec<Vec<i64>> = vec![Vec::new()];
    for _ in 0..registers {
        assignments = assignments
            .into_iter()
            .flat_map(|prefix| (-REACH..=REACH).map(move |v| [prefix.clone(), vec![v]].concat()))
            .collect();
    }
    let value = |assignment: &[i64], node: Node| match node {
        Node::Zero => 0,
        Node::Reg(i) => assignment[i as usize],
    };
    for stated in sets {
        let mut differences = Differences::default();
        for &reg in &regs {
            differences.bound(reg, Node::Zero, REACH);
            differences.bound(Node::Zero, reg, REACH);
        }
        for &(x, y, c) in &stated {
            differences.bound(x, y, c);
        }
        let feasible: Vec<&Vec<i64>> = assignments
            .iter()
            .filter(|a| stated.iter().all(|&(x, y, c)| value(a, x) - value(a, y) <= c))
            .collect();
        for &x in &nodes {
            for &y in &nodes {
                for c in -2 * REACH - 1..=2 * REACH + 1 {
                    let expected = !feasible.is_empty() && feasible.iter().all(|a| value(a, x) - value(a, y) <= c);
                    let answered = holds(&differences, x, y, c);
                    if answered != expected {
                        return Some(WrongAnswer { stated, asked: (x, y, c), answered });
                    }
                }
            }
        }
    }
    None
}

fn pairs_of_bounds() -> impl Iterator<Item = Vec<Bound>> {
    let pool = pool(&[Node::Zero, Node::Reg(0), Node::Reg(1)]);
    let count = pool.len();
    (0..count)
        .map(|a| vec![a])
        .chain((0..count).flat_map(move |a| (0..count).map(move |b| vec![a, b])))
        .map(move |picks| bounds_from(&pool, &picks))
}

fn scattered_bounds() -> impl Iterator<Item = Vec<Bound>> {
    let pool = pool(&[Node::Zero, Node::Reg(0), Node::Reg(1), Node::Reg(2)]);
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    (0..300).map(move |_| {
        let picks: Vec<usize> = (0..4)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed % pool.len() as u64) as usize
            })
            .collect();
        bounds_from(&pool, &picks)
    })
}

#[test]
fn the_scope_implies_exactly_what_every_assignment_meeting_its_bounds_meets() {
    let holds = |d: &Differences, x: Node, y: Node, c: i64| d.holds(x, y, c);
    assert_eq!(first_wrong_answer(2, pairs_of_bounds(), holds), None, "every set of one or two bounds on two registers");
    assert_eq!(first_wrong_answer(3, scattered_bounds(), holds), None, "300 sets of four bounds on three registers");
    let backwards = |d: &Differences, x: Node, y: Node, c: i64| d.holds(y, x, c);
    assert_eq!(
        first_wrong_answer(2, pairs_of_bounds(), backwards),
        Some(WrongAnswer { stated: vec![(Node::Zero, Node::Reg(0), -3)], asked: (Node::Zero, Node::Reg(0), -3), answered: false }),
        "a scope that reads its bounds backwards"
    );
}

#[test]
fn a_sums_fact_holds_every_wrapped_sum_of_values_in_its_operands() {
    let func = Function::new();
    let ctx = FactContext::new(&func, 64);
    let sum = |x: u64, y: u64| low(x + y, NARROW);
    assert_eq!(first_wrong_binary(NARROW, |a, b| ctx.add(a, b, NARROW), sum), None);
    assert_eq!(
        first_wrong_binary(NARROW, |a, b| clamping_add(a, b, NARROW), sum),
        Some(Wrong {
            inputs: vec![(0, 1), (1, 15)],
            values: vec![1, 15],
            claimed: range(NARROW, (1, 15)),
        })
    );
}

#[test]
fn an_offsets_fact_holds_every_wrapped_offset_of_values_in_its_operand() {
    let func = Function::new();
    let ctx = FactContext::new(&func, 64);
    let reach = 1i64 << NARROW;
    for by in -reach..=reach {
        let moved = |x: u64| low(x.wrapping_add_signed(by), NARROW);
        assert_eq!(first_wrong_unary(NARROW, |a| ctx.offset(a, NARROW, by), moved), None, "by {by}");
    }
    let unbounded = |a: &Fact| match a {
        Fact::Range { bit_width, min, max } => Some(Fact::Range { bit_width: *bit_width, min: min + 1, max: max + 1 }),
        _ => None,
    };
    assert_eq!(
        first_wrong_unary(NARROW, unbounded, |x| low(x + 1, NARROW)),
        Some(Wrong { inputs: vec![(0, 15)], values: vec![15], claimed: range(NARROW, (1, 16)) })
    );
}

#[test]
fn a_scaled_or_shifted_fact_holds_every_wrapped_product_of_values_in_its_operand() {
    let func = Function::new();
    let ctx = FactContext::new(&func, 64);
    for factor in 0..=(1u32 << NARROW) {
        let scaled = |x: u64| low(x * u64::from(factor), NARROW);
        assert_eq!(first_wrong_unary(NARROW, |a| ctx.scale(a, NARROW, factor), scaled), None, "by {factor}");
    }
    for amount in 0..=(NARROW + 2) {
        let shifted = |x: u64| low(x.checked_shl(amount.into()).unwrap_or(0), NARROW);
        assert_eq!(first_wrong_unary(NARROW, |a| ctx.shl(a, NARROW, amount), shifted), None, "by {amount}");
    }
    let unwrapped = |a: &Fact| match a {
        Fact::Range { bit_width, min, max } => Some(Fact::Range { bit_width: *bit_width, min: min * 2, max: max * 2 }),
        _ => None,
    };
    assert_eq!(
        first_wrong_unary(NARROW, unwrapped, |x| low(x * 2, NARROW)),
        Some(Wrong { inputs: vec![(1, 8)], values: vec![8], claimed: range(NARROW, (2, 16)) })
    );
}

#[test]
fn an_extended_or_truncated_fact_holds_the_value_the_machine_makes() {
    let func = Function::new();
    let ctx = FactContext::new(&func, 64);
    let zero_extended = |x: u64| low(x, NARROW);
    let sign_extended = |x: u64| {
        let v = low(x, NARROW);
        if v >> (NARROW - 1) == 1 { v | (((1u64 << WIDE) - 1) ^ ((1u64 << NARROW) - 1)) } else { v }
    };
    for source in [NARROW, WIDE] {
        let into = |op: &dyn Fn(&Fact) -> Option<Fact>, machine: &dyn Fn(u64) -> u64| {
            first_wrong_unary(source, op, machine)
        };
        assert_eq!(into(&|a| ctx.uextend(a, NARROW, WIDE), &zero_extended), None, "from a {source}-bit fact");
        assert_eq!(into(&|a| ctx.sextend(a, NARROW, WIDE), &sign_extended), None, "from a {source}-bit fact");
    }
    assert_eq!(first_wrong_unary(WIDE, |a| ctx.truncate(a, WIDE, NARROW), zero_extended), None);
    let kept_whole = |a: &Fact| match a {
        Fact::Range { min, max, .. } => Some(Fact::Range { bit_width: WIDE, min: *min, max: *max }),
        _ => None,
    };
    assert_eq!(
        first_wrong_unary(WIDE, kept_whole, zero_extended),
        Some(Wrong { inputs: vec![(1, 16)], values: vec![16], claimed: range(WIDE, (1, 16)) })
    );
}

#[test]
fn an_intersection_holds_every_value_both_facts_hold() {
    let both = |a: Span, b: Span, x: u64| a.0 <= x && x <= a.1 && b.0 <= x && x <= b.1;
    let first_wrong = |op: &dyn Fn(&Fact, &Fact) -> Fact| {
        spans(NARROW).into_iter().find_map(|a| {
            spans(NARROW).into_iter().find_map(|b| {
                let claimed = op(&range(NARROW, a), &range(NARROW, b));
                (0..1u64 << NARROW)
                    .find(|&x| both(a, b, x) && !holds(&claimed, x))
                    .map(|x| Wrong { inputs: vec![a, b], values: vec![x], claimed: claimed.clone() })
            })
        })
    };
    assert_eq!(first_wrong(&Fact::intersect), None);
    let left_only = |a: &Fact, _: &Fact| match a {
        Fact::Range { bit_width, max, .. } => Fact::Range { bit_width: *bit_width, min: *max, max: *max },
        _ => Fact::Conflict,
    };
    assert_eq!(
        first_wrong(&left_only),
        Some(Wrong { inputs: vec![(0, 1), (0, 0)], values: vec![0], claimed: range(NARROW, (1, 1)) })
    );
}

#[test]
fn a_fact_subsumes_another_only_when_every_value_it_holds_the_other_holds() {
    let func = Function::new();
    let ctx = FactContext::new(&func, 64);
    let first_wrong = |subsumes: &dyn Fn(&Fact, &Fact) -> bool| {
        spans(NARROW).into_iter().find_map(|a| {
            spans(NARROW).into_iter().find_map(|b| {
                let (lhs, rhs) = (range(NARROW, a), range(NARROW, b));
                if !subsumes(&lhs, &rhs) {
                    return None;
                }
                (a.0..=a.1).find(|&x| !holds(&rhs, x)).map(|x| Wrong { inputs: vec![a, b], values: vec![x], claimed: rhs })
            })
        })
    };
    assert_eq!(first_wrong(&|a, b| ctx.subsumes(a, b)), None);
    let upper_only = |a: &Fact, b: &Fact| match (a, b) {
        (Fact::Range { max: l, .. }, Fact::Range { max: r, .. }) => l <= r,
        _ => false,
    };
    assert_eq!(
        first_wrong(&upper_only),
        Some(Wrong { inputs: vec![(0, 0), (1, 1)], values: vec![0], claimed: range(NARROW, (1, 1)) })
    );
}

const CONSTANTS: &str = "
function %f0() {
block0:
    v0 ! range(64, 0, 0) = iconst.i64 0
    v1 ! range(64, 1, 1) = iconst.i64 1
    v2 ! range(64, 0xfff, 0xfff) = iconst.i64 0xfff
    v3 ! range(64, 0x10000, 0x10000) = iconst.i64 0x10000
    v4 ! range(64, 0xffffc, 0xffffc) = iconst.i64 0xffffc
    v5 ! range(64, 0x1_0000_0000, 0x1_0000_0000) = iconst.i64 0x1_0000_0000
    v6 ! range(64, 0x1_0000_0000_0000, 0x1_0000_0000_0000) = iconst.i64 0x1_0000_0000_0000
    v7 ! range(64, 0xffff_0000_0000_0000, 0xffff_0000_0000_0000) = iconst.i64 0xffff_0000_0000_0000
    v8 ! range(64, 0xffff_0000_0000_ffff, 0xffff_0000_0000_ffff) = iconst.i64 0xffff_0000_0000_ffff
    return
}

function %f1() -> i32 {
block0:
    v0 = iconst.i32 0x10_0010
    return v0
}

function %f2() -> i64 {
block0:
    v0 = iconst.i64 0x9_ffff_ffff
    return v0
}

function %f3() -> i64 {
block0:
    v0 = iconst.i64 0xffff_fff7
    return v0
}

function %f4() -> i64 {
block0:
    v0 ! range(64, 0x1_0001_ffff_ffff, 0x1_0001_ffff_ffff) = iconst.i64 0x1_0001_ffff_ffff
    return v0
}
";

const CONSTANT_CLAIMED_ABOVE_ITSELF: &str = "
function %f0() -> i64 {
block0:
    v0 ! range(64, 2, 2) = iconst.i64 1
    return v0
}
";

#[test]
fn a_constant_checks_against_its_own_value_and_nothing_else() {
    for target in TARGETS {
        assert_eq!(outcomes(target, CONSTANTS), ["checks"; 5], "on {target}");
        assert_eq!(outcomes(target, CONSTANT_CLAIMED_ABOVE_ITSELF), ["UnsupportedFact"], "on {target}");
    }
}

const SUMS: &str = "
function %f0(i32, i32) -> i32 {
block0(v0 ! range(32, 0, 0x100): i32, v1 ! range(32, 0, 0x80): i32):
    v2 ! range(32, 0, 0x180) = iadd.i32 v0, v1
    return v2
}

function %f1(i32) -> i32 {
block0(v0 ! range(32, 0, 0x100): i32):
    v1 ! range(32, 0, 1) = iconst.i32 1
    v2 ! range(32, 0, 0x101) = iadd.i32 v0, v1
    return v2
}

function %f2(i32) -> i32 {
block0(v0 ! range(32, 0, 0x100): i32):
    v1 ! range(32, 0, 1) = iconst.i32 1
    v2 ! range(32, 0, 0x102) = iadd.i32 v0, v1
    return v2
}

function %f3(i32) -> i64 {
block0(v0: i32):
    v1 ! range(32, 0, 1) = iconst.i32 1
    v2 ! range(32, 0, 0xffff_ffff) = iadd.i32 v0, v1
    v3 ! range(64, 0, 0xffff_ffff) = uextend.i64 v2
    return v3
}

function %f4(i32) -> i64 {
block0(v0: i32):
    v1 ! range(32, 0, 1) = iconst.i32 1
    v2 ! range(32, 0, 0xffff_ffff) = iadd.i32 v0, v1
    v3 ! range(64, 0, 0xffff_ffff) = uextend.i64 v2
    v4 ! range(64, 0, 0x1) = iconst.i64 1
    v5 ! range(64, 0, 0x1_0000_0000) = iadd.i64 v3, v4
    return v5
}

function %f5(i32, i32) -> i32 {
block0(v0 ! range(32, 0, 0x100): i32, v1 ! range(32, 0, 0x200): i32):
  v2 = iconst.i32 2
  v3 ! range(32, 0, 0x400) = ishl.i32 v0, v2
  v4 ! range(32, 0, 0x600) = iadd.i32 v1, v3
  return v4
}

function %f6(i32, i64) -> i64 {
block0(v0 ! range(32, 0, 0x100): i32, v1 ! range(64, 0, 0x200): i64):
  v2 ! range(64, 0, 0x100) = uextend.i64 v0
  v3 ! range(64, 0, 0x300) = iadd.i64 v1, v2
  return v3
}
";

const SUMS_CLAIMED_ONE_SHORT: &str = "
function %f0(i32, i32) -> i32 {
block0(v0 ! range(32, 0, 0x100): i32, v1 ! range(32, 0, 0x80): i32):
    v2 ! range(32, 0, 0x17f) = iadd.i32 v0, v1
    return v2
}

function %f1(i32) -> i32 {
block0(v0 ! range(32, 0, 0x100): i32):
    v1 ! range(32, 0, 1) = iconst.i32 1
    v2 ! range(32, 0, 0x100) = iadd.i32 v0, v1
    return v2
}

function %f3(i32) -> i64 {
block0(v0: i32):
    v1 ! range(32, 0, 1) = iconst.i32 1
    v2 ! range(32, 0, 0xffff_fffe) = iadd.i32 v0, v1
    v3 ! range(64, 0, 0xffff_fffe) = uextend.i64 v2
    return v3
}

function %f4(i32) -> i64 {
block0(v0: i32):
    v1 ! range(32, 0, 1) = iconst.i32 1
    v2 ! range(32, 0, 0xffff_ffff) = iadd.i32 v0, v1
    v3 ! range(64, 0, 0xffff_ffff) = uextend.i64 v2
    v4 ! range(64, 0, 0x1) = iconst.i64 1
    v5 ! range(64, 0, 0xffff_ffff) = iadd.i64 v3, v4
    return v5
}

function %f5(i32, i32) -> i32 {
block0(v0 ! range(32, 0, 0x100): i32, v1 ! range(32, 0, 0x200): i32):
  v2 = iconst.i32 2
  v3 ! range(32, 0, 0x400) = ishl.i32 v0, v2
  v4 ! range(32, 0, 0x5ff) = iadd.i32 v1, v3
  return v4
}

function %f6(i32, i64) -> i64 {
block0(v0 ! range(32, 0, 0x100): i32, v1 ! range(64, 0, 0x200): i64):
  v2 ! range(64, 0, 0x100) = uextend.i64 v0
  v3 ! range(64, 0, 0x2ff) = iadd.i64 v1, v2
  return v3
}
";

#[test]
fn a_sum_checks_up_to_the_sum_of_its_operands_bounds_and_is_refused_one_below() {
    for target in TARGETS {
        assert_eq!(outcomes(target, SUMS), ["checks"; 7], "on {target}");
        assert_eq!(outcomes(target, SUMS_CLAIMED_ONE_SHORT), ["UnsupportedFact"; 6], "on {target}");
    }
}

const EXTENSIONS: &str = "
function %f0(i32) -> i64 {
block0(v0 ! range(32, 42, 0xffff_fffe): i32):
  v1 ! range(64, 1, 0xffff_ffff) = uextend.i64 v0
  return v1
}

function %f1(i32) -> i64 {
block0(v0 ! range(16, 0, 0xffff): i32):
  v1 ! range(64, 0, 0xffff_ffff) = uextend.i64 v0
  return v1
}
";

const EXTENSION_CLAIMED_NARROWER: &str = "
function %f0(i32) -> i64 {
block0(v0 ! range(32, 0, 0xffff_ffff): i32):
  v1 ! range(64, 0, 0xffff_0000) = uextend.i64 v0
  return v1
}
";

#[test]
fn a_zero_extension_keeps_its_operands_range_and_is_refused_a_narrower_one() {
    for target in TARGETS {
        assert_eq!(outcomes(target, EXTENSIONS), ["checks"; 2], "on {target}");
        assert_eq!(outcomes(target, EXTENSION_CLAIMED_NARROWER), ["UnsupportedFact"], "on {target}");
    }
}

const SHIFTS: &str = "
function %f0(i32) -> i32 {
block0(v0 ! range(32, 1, 0x100): i32):
  v1 = iconst.i32 2
  v2 ! range(32, 4, 0x400) = ishl.i32 v0, v1
  return v2
}

function %f1(i32) -> i32 {
block0(v0: i32):
  v1 = iconst.i32 2
  v2 ! range(32, 0, 0xffff_ffff) = ishl.i32 v0, v1
  return v2
}
";

const SHIFT_CLAIMED_ONE_SHORT: &str = "
function %f0(i32) -> i32 {
block0(v0 ! range(32, 1, 0x100): i32):
  v1 = iconst.i32 2
  v2 ! range(32, 4, 0x3ff) = ishl.i32 v0, v1
  return v2
}
";

#[test]
fn a_left_shift_by_a_constant_scales_its_operands_range_and_is_refused_one_below() {
    for target in TARGETS {
        assert_eq!(outcomes(target, SHIFTS), ["checks"; 2], "on {target}");
        assert_eq!(outcomes(target, SHIFT_CLAIMED_ONE_SHORT), ["UnsupportedFact"], "on {target}");
    }
}

const BLOCK_PARAMETERS_WIDENED: &str = "
function %f0(i64, i32) -> i64 {
block0(v0 ! range(64, 0, 0x100): i64, v1: i32):
    v2 ! range(64, 0, 0x100) = iconst.i64 0x100
    v3 ! range(64, 0, 0x200) = iadd v0, v2
    brif v1, block1(v0), block2(v3)

block1(v4 ! range(64, 0, 0x1000): i64):
    jump block3(v4)

block2(v5 ! range(64, 0, 0x2000): i64):
    jump block3(v5)

block3(v6 ! range(64, 0, 0x2001): i64):
    return v6
}
";

const BLOCK_PARAMETER_NARROWED: &str = "
function %f0(i64, i32) -> i64 {
block0(v0 ! range(64, 0, 0x100): i64, v1: i32):
    v2 ! range(64, 0, 0x100) = iconst.i64 0x100
    v3 ! range(64, 0, 0x200) = iadd v0, v2
    brif v1, block1(v0), block2(v3)

block1(v4 ! range(64, 0, 0xff): i64):
    jump block3(v4)

block2(v5 ! range(64, 0, 0x1ff): i64):
    jump block3(v5)

block3(v6 ! range(64, 0, 1): i64):
    return v6
}
";

#[test]
fn a_block_parameter_may_widen_what_every_branch_passes_it_but_never_narrow_it() {
    for target in TARGETS {
        assert_eq!(outcomes(target, BLOCK_PARAMETERS_WIDENED), ["checks"], "on {target}");
        assert_eq!(outcomes(target, BLOCK_PARAMETER_NARROWED), ["UnsupportedFact"], "on {target}");
    }
}

const STRUCT_FIELDS_IN_ORDER: &str = "
function %f0(i64) -> i32 {
    mt0 = struct 8 { 0: i32, 4: i32 readonly }

block0(v0 ! mem(mt0, 0, 0): i64):
    v1 = load.i32 v0+0
    v2 = load.i32 v0+4
    v3 = iadd.i32 v1, v2
    return v3
}

function %f1(i64) -> i32 {
    mt0 = struct 8 { 0: i64 readonly ! mem(mt1, 0, 0) }
    mt1 = memory 0x1_0000_0000

block0(v0 ! mem(mt0, 0, 0): i64):
    v1 ! mem(mt1, 0, 0) = load.i64 checked v0
    v2 = load.i32 v1+0x1000
    return v2
}
";

const STRUCT_FIELDS_MISPLACED: &str = "
function %f0(i64) -> i32 {
    mt0 = struct 8 { 4: i32, 0: i32 }

block0(v0 ! mem(mt0, 0, 0): i64):
    v1 = load.i32 v0+0
    return v1
}

function %f1(i64) -> i32 {
    mt0 = struct 8 { 0: i32, 6: i32 }

block0(v0 ! mem(mt0, 0, 0): i64):
    v1 = load.i32 v0+0
    return v1
}

function %f2(i64) -> i32 {
    mt0 = struct 8 { 0: i32, 0xffff_ffff_ffff_ffff: i32 }

block0(v0 ! mem(mt0, 0, 0): i64):
    v1 = load.i32 v0+0
    return v1
}
";

#[test]
fn a_struct_type_verifies_only_with_its_fields_in_order_and_inside_it() {
    assert_eq!(verifier_messages(STRUCT_FIELDS_IN_ORDER), [Vec::<String>::new(), Vec::new()]);
    assert_eq!(
        verifier_messages(STRUCT_FIELDS_MISPLACED),
        [
            vec!["memory type mt0 has a field at offset 0, which is out-of-order".to_string()],
            vec!["memory type mt0 has a field at offset 6 of size 4 that overflows the struct size 8".to_string()],
            vec!["memory type mt0 has a field at offset 18446744073709551615 of size 4; offset plus size overflows a u64"
                .to_string()],
        ]
    );
    for target in TARGETS {
        assert_eq!(outcomes(target, STRUCT_FIELDS_IN_ORDER), ["checks"; 2], "on {target}");
    }
}

const LOADS_INSIDE: &str = "
function %f0(i64, i32) -> i64 {
    mt0 = memory 0x1_0000_0000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(32, 0, 0x100): i32):
    v2 ! range(64, 0, 0x100) = uextend.i64 v1
    v3 ! mem(mt0, 0, 8) = iadd.i64 v0, v2
    v4 = load.i64 checked v3
    return v4
}

function %f1(i64, i32) -> i64 {
    mt0 = memory 0x1_0000_0008
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(32, 0, 0xffff_ffff): i32):
    v2 ! range(64, 0, 0xffff_ffff) = uextend.i64 v1
    v3 ! mem(mt0, 0, 0xffff_ffff) = iadd.i64 v0, v2
    v4 = load.i64 checked v3
    return v4
}

function %f2(i64, i32) -> i8 {
    mt0 = memory 0x1000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(32, 0, 0xfff): i32):
    v2 ! range(64, 0, 0xfff) = uextend.i64 v1
    v3 ! mem(mt0, 0, 0xfff) = iadd.i64 v0, v2
    v4 = load.i8 checked v3
    return v4
}

function %f3(i64, i64) -> i8 {
    mt0 = memory 0x1000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(64, 0, 0xfff): i64):
    v2 ! mem(mt0, 0, 0xfff) = iadd.i64 v0, v1
    v3 = load.i8 checked v2
    return v3
}

function %f4(i64, i32) -> i64 {
    mt0 = memory 0x8000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(32, 0, 0xfff): i32):
    v2 ! range(64, 0, 0xfff) = uextend.i64 v1
    v3 = iconst.i32 3
    v4 ! range(64, 0, 0x7ff8) = ishl.i64 v2, v3
    v5 ! mem(mt0, 0, 0x7ff8) = iadd.i64 v0, v4
    v6 = load.i64 checked v5
    return v6
}

function %f5(i64, i64) -> i64 {
    mt0 = memory 0x8000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(64, 0, 0xfff): i64):
    v2 = iconst.i32 3
    v3 ! range(64, 0, 0x7ff8) = ishl.i64 v1, v2
    v4 ! mem(mt0, 0, 0x7ff8) = iadd.i64 v0, v3
    v5 = load.i64 checked v4
    return v5
}

function %f6(i64) -> i64 {
    mt0 = memory 0x8000
block0(v0 ! mem(mt0, 0, 0): i64):
    v2 = iconst.i64 8
    v3 ! mem(mt0, 8, 8) = iadd.i64 v0, v2
    v4 = load.i64 checked v3
    return v4
}

function %f7(i64) -> i64 {
    mt0 = memory 0x8000
block0(v0 ! mem(mt0, 8, 8): i64):
    v2 = iconst.i64 8
    v3 ! mem(mt0, 0, 0) = isub.i64 v0, v2
    v4 = load.i64 checked v3
    return v4
}
";

const LOADS_PAST_THE_END: &str = "
function %f0(i64, i32) -> i64 {
    mt0 = memory 0x1000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(32, 0, 0x1000): i32):
    v2 ! range(64, 0, 0x100) = uextend.i64 v1
    v3 ! mem(mt0, 0, 0x100) = iadd.i64 v0, v2
    v4 = load.i64 checked v3
    return v4
}

function %f1(i64, i32) -> i64 {
    mt0 = memory 0x1_0000_0000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(32, 0, 0xffff_ffff): i32):
    v2 ! range(64, 0, 0xffff_ffff) = uextend.i64 v1
    v3 ! mem(mt0, 0, 0xffff_ffff) = iadd.i64 v0, v2
    v4 = load.i64 checked v3
    return v4
}

function %f2(i64, i32) -> i8 {
    mt0 = memory 0x1000
block0(v0 ! mem(mt0, 0, 0x1000): i64, v1 ! range(32, 0, 0x1000): i32):
    v2 ! range(64, 0, 0x100) = uextend.i64 v1
    v3 ! mem(mt0, 0, 0x100) = iadd.i64 v0, v2
    v4 = load.i8 checked v3
    return v4
}

function %f3(i64, i64) -> i8 {
    mt0 = memory 0x100
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(64, 0, 0xfff): i64):
    v2 ! mem(mt0, 0, 0xfff) = iadd.i64 v0, v1
    v3 = load.i8 checked v2
    return v3
}

function %f4(i64, i32) -> i64 {
    mt0 = memory 0x7000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(32, 0, 0xfff): i32):
    v2 ! range(64, 0, 0xfff) = uextend.i64 v1
    v3 = iconst.i32 3
    v4 ! range(64, 0, 0x7ff8) = ishl.i64 v2, v3
    v5 ! mem(mt0, 0, 0x7ff8) = iadd.i64 v0, v4
    v6 = load.i64 checked v5
    return v6
}

function %f5(i64, i64) -> i64 {
    mt0 = memory 0x7000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(64, 0, 0xfff): i64):
    v2 = iconst.i32 3
    v3 ! range(64, 0, 0x7ff8) = ishl.i64 v1, v2
    v4 ! mem(mt0, 0, 0x7ff8) = iadd.i64 v0, v3
    v5 = load.i64 checked v4
    return v5
}
";

#[test]
fn a_checked_load_is_refused_when_its_address_can_reach_past_the_memory() {
    for target in TARGETS {
        assert_eq!(outcomes(target, LOADS_INSIDE), ["checks"; 8], "on {target}");
    }
    assert_eq!(outcomes(ARM, LOADS_PAST_THE_END), ["OutOfBounds"; 6]);
    assert_eq!(
        outcomes(X64, LOADS_PAST_THE_END),
        ["UnsupportedFact", "OutOfBounds", "UnsupportedFact", "OutOfBounds", "OutOfBounds", "OutOfBounds"]
    );
}

fn loaded_pointer(flags: &str, claim: &str) -> String {
    format!(
        "
function %f0(i64) -> i64 {{
    mt0 = struct 8 {{ 0: i64 readonly ! mem(mt1, 0, 0) }}
    mt1 = memory 0x1000
block0(v0 ! mem(mt0, 0, 0): i64):
    v1 ! {claim} = load.i64 {flags} v0
    return v1
}}

function %f1(i64) -> i64 {{
    mt0 = struct 8 {{ 0: i64 readonly ! mem(mt1, 0, 0) }}
    mt1 = memory 0x1000
block0(v0 ! mem(mt0, 0, 0): i64):
    v1 ! {claim} = atomic_load.i64 {flags} v0
    return v1
}}
"
    )
}

#[test]
fn a_load_states_its_results_fact_only_from_a_checked_access_to_a_field_that_gives_it() {
    for target in TARGETS {
        assert_eq!(outcomes(target, &loaded_pointer("checked", "mem(mt1, 0, 0)")), ["checks"; 2], "on {target}");
        assert_eq!(outcomes(target, &loaded_pointer("checked", "mem(mt1, 8, 8)")), ["UnsupportedFact"; 2], "on {target}");
        assert_eq!(outcomes(target, &loaded_pointer("", "mem(mt1, 0, 0)")), ["UnsupportedFact"; 2], "on {target}");
    }
}

fn atomic_updates(reach: &str) -> String {
    format!(
        "
function %f0(i64, i64) -> i64 {{
    mt0 = memory 0x1000
block0(v0 ! mem(mt0, 0, {reach}): i64, v1: i64):
    v2 = atomic_rmw.i64 checked add v0, v1
    return v2
}}

function %f1(i64, i64, i64) -> i64 {{
    mt0 = memory 0x1000
block0(v0 ! mem(mt0, 0, {reach}): i64, v1: i64, v2: i64):
    v3 = atomic_cas.i64 checked v0, v1, v2
    return v3
}}
"
    )
}

#[test]
fn a_checked_atomic_update_is_refused_when_its_address_can_reach_past_the_memory() {
    for (target, features) in [(ARM, &[][..]), (ARM, &["has_lse"][..]), (X64, &[][..])] {
        let outcomes = |text: &str| outcomes_with(target, "none", features, text);
        assert_eq!(outcomes(&atomic_updates("0xff8")), ["checks"; 2], "on {target} with {features:?}");
        assert_eq!(outcomes(&atomic_updates("0xff9")), ["OutOfBounds"; 2], "on {target} with {features:?}");
    }
}

const BYTE_IN_A_FULL_RANGE_MEMORY: &str = "
function %f0(i64 vmctx, i32) -> i8 {
    mt0 = memory 0x1_0000_0000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(32, 0, 0xffff_ffff): i32):
    v2 ! range(64, 0, 0xffff_ffff) = uextend.i64 v1
    v3 ! mem(mt0, 0, 0xffff_ffff) = iadd.i64 v0, v2
    v4 = load.i8 checked v3
    return v4
}
";

const BYTE_IN_A_HALF_RANGE_MEMORY: &str = "
function %f0(i64 vmctx, i32) -> i8 {
    mt0 = memory 0x8000_0000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(32, 0, 0xffff_ffff): i32):
    v2 ! range(64, 0, 0xffff_ffff) = uextend.i64 v1
    v3 ! mem(mt0, 0, 0xffff_ffff) = iadd.i64 v0, v2
    v4 = load.i8 checked v3
    return v4
}

function %f1(i64 vmctx, i32) -> i8 {
    mt0 = memory 0x8000_0000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(32, 0, 0xffff_ffff): i32):
    v2 ! range(64, 0, 0xffff_ffff) = uextend.i64 v1
    v3 ! mem(mt0, 0, 0) = iadd.i64 v0, v2
    v4 = load.i8 checked v3
    return v4
}
";

#[test]
fn a_whole_32_bit_offset_fits_a_4_gib_memory_and_not_a_2_gib_one() {
    for target in TARGETS {
        assert_eq!(outcomes(target, BYTE_IN_A_FULL_RANGE_MEMORY), ["checks"], "on {target}");
        assert_eq!(outcomes(target, BYTE_IN_A_HALF_RANGE_MEMORY), ["OutOfBounds"; 2], "on {target}");
    }
}

const FIELDS_USED_AS_DECLARED: &str = "
function %f0(i64) -> i64 {
    mt0 = struct 8 { 0: i64 ! mem(mt1, 0, 0) }
    mt1 = memory 0x1_0000_0000
block0(v0 ! mem(mt0, 0, 0): i64):
    v1 ! mem(mt1, 0, 0) = load.i64 checked v0
    return v1
}

function %f1(i64, i64) {
    mt0 = struct 8 { 0: i64 ! mem(mt1, 0, 0) }
    mt1 = memory 0x1_0000_0000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! mem(mt1, 0, 0): i64):
    store.i64 checked v1, v0
    return
}
";

const FIELDS_USED_OTHERWISE: &str = "
function %f0(i64) -> i64 {
    mt0 = struct 8 { 0: i64 ! mem(mt1, 0, 0) }
    mt1 = memory 0x1_0000_0000
block0(v0 ! mem(mt0, 0, 0): i64):
    v1 ! mem(mt1, 8, 8) = load.i64 checked v0
    return v1
}

function %f1(i64, i64) {
    mt0 = struct 8 { 0: i64 ! mem(mt1, 0, 0) }
    mt1 = memory 0x1_0000_0000
block0(v0 ! mem(mt0, 0, 0): i64, v1 ! mem(mt1, 8, 8): i64):
    store.i64 checked v1, v0
    return
}

function %f2(i64) -> i32 {
    mt0 = struct 8 { 0: i32 ! range(32, 0, 1), 4: i32 }

block0(v0 ! mem(mt0, 0, 8): i64):
    v1 ! range(32, 0, 1) = load.i32 checked v0+0
    return v1
}
";

#[test]
fn a_field_gives_a_load_its_fact_and_takes_only_a_store_that_meets_it() {
    for target in TARGETS {
        assert_eq!(outcomes(target, FIELDS_USED_AS_DECLARED), ["checks"; 2], "on {target}");
        assert_eq!(
            outcomes(target, FIELDS_USED_OTHERWISE),
            ["UnsupportedFact", "InvalidStoredFact", "OutOfBounds"],
            "on {target}"
        );
    }
}

fn through_a_base_pointer(memory: &str, field: &str) -> String {
    format!(
        "
function %f0(i64, i32) -> i64 {{
    mt0 = struct 16 {{ 0: i64 readonly ! mem(mt1, 0, 0), 8: i64 readonly }}
    mt1 = memory {memory}

block0(v0 ! mem(mt0, 0, 0): i64, v1: i32):
    v2 ! mem(mt1, 0, 0) = load.i64 checked v0+{field}
    v3 ! range(64, 0, 0xffff_ffff) = uextend.i64 v1
    v4 ! mem(mt1, 0, 0xffff_ffff) = iadd.i64 v2, v3
    v5 = load.i64 checked v4
    return v5
}}
"
    )
}

#[test]
fn a_base_pointer_loaded_from_its_field_reaches_the_memory_that_field_names() {
    for target in TARGETS {
        assert_eq!(outcomes(target, &through_a_base_pointer("0x1_8000_0000", "0")), ["checks"], "on {target}");
        assert_eq!(outcomes(target, &through_a_base_pointer("0x1_0000_0000", "0")), ["OutOfBounds"], "on {target}");
        assert_eq!(outcomes(target, &through_a_base_pointer("0x1_8000_0000", "8")), ["UnsupportedFact"], "on {target}");
    }
}

fn optimized_load(memory: &str) -> String {
    format!(
        "
function %f0(i64, i32) -> i64 {{
    mt0 = struct 8 {{ 0: i64 readonly ! mem(mt1, 0, 0) }}
    mt1 = memory {memory}

block0(v0 ! mem(mt0, 0, 0): i64, v1: i32):
    v2 ! mem(mt1, 0, 0) = load.i64 checked v0+0
    v3 ! range(64, 0, 0xffff_ffff) = uextend.i64 v1
    v4 = iconst.i64 0
    v5 = iadd.i64 v3, v4
    v6 ! mem(mt1, 0, 0xffff_ffff) = iadd.i64 v2, v5
    v7 = load.i64 checked v6
    return v7
}}

function %f1(i64, i32) -> i64 {{
    mt0 = struct 8 {{ 0: i64 readonly ! mem(mt1, 0, 0) }}
    mt1 = memory {memory}

block0(v0 ! mem(mt0, 0, 0): i64, v1: i32):
    v2 ! mem(mt1, 0, 0) = load.i64 checked notrap readonly v0+0
    v3 ! range(64, 0, 0xffff_ffff) = uextend.i64 v1
    v4 = iconst.i64 0
    v5 = iadd.i64 v3, v4
    v6 ! mem(mt1, 0, 0xffff_ffff) = iadd.i64 v2, v5
    v7 = load.i64 checked v6

    v8 = load.i64 checked notrap readonly v0+0
    v9 = uextend.i64 v1
    v10 ! mem(mt1, 0, 0xffff_ffff) = iadd.i64 v8, v9
    v11 = load.i64 checked v10

    v12 = iadd.i64 v7, v11

    return v12
}}
"
    )
}

const REDUNDANT_LOADS: &str = "
function %f0(i64, i32) -> i64 {
    mt0 = struct 8 { 0: i64 readonly ! mem(mt1, 0, 0) }
    mt1 = memory 0x1_8000_0000

block0(v0 ! mem(mt0, 0, 0): i64, v1: i32):
    v2 ! mem(mt1, 0, 0) = load.i64 checked notrap readonly aligned v0+0
    brif v1, block1, block2

block1:
    v3 ! mem(mt1, 0, 0) = load.i64 checked notrap readonly aligned v0+0
    return v3

block2:
    v4 ! mem(mt1, 0, 0) = load.i64 checked notrap readonly aligned v0+0
    return v4
}
";

fn merged_stores(field: &str) -> String {
    format!(
        "
function %f0(i64, i32) {{
    mt0 = struct 4 {{ 0: i32 ! {field} }}

block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(32, 0, 1): i32):
    v2 ! range(32, 1, 1) = iconst.i32 1
    v3 ! range(32, 1, 2) = iadd.i32 v1, v2

    v4 ! range(32, 1, 1) = iconst.i32 1
    v5 ! range(32, 1, 3) = iadd.i32 v1, v4

    store.i32 checked v3, v0
    store.i32 checked v5, v0

    return
}}
"
    )
}

fn folded_onto_a_parameter(declared: &str) -> String {
    format!(
        "
function %f0(i64, i64) -> i64 {{
    mt0 = memory 0x10
block0(v0 ! mem(mt0, 0, 0): i64, v1{declared}: i64):
    v2 = iconst.i64 0
    v3 ! range(64, 0, 0) = iadd v1, v2
    v4 ! mem(mt0, 0, 0) = iadd v0, v3
    v5 = load.i64 checked v4
    return v5
}}
"
    )
}

fn promoted_onto_a_parameter(declared: &str) -> String {
    format!(
        "
function %f0(i64, i64) -> i64 {{
    ss0 = explicit_slot 8
    mt0 = memory 0x10
block0(v0 ! mem(mt0, 0, 0): i64, v1{declared}: i64):
    v2 = stack_addr.i64 ss0
    store notrap v1, v2
    v3 ! range(64, 0, 0) = load.i64 notrap v2
    v4 ! mem(mt0, 0, 0) = iadd v0, v3
    v5 = load.i64 checked v4
    return v5
}}
"
    )
}

fn promoted_outcomes(target: &str, text: &str) -> Vec<String> {
    let isa = isa(target, "none", &[]);
    functions(text)
        .into_iter()
        .map(|mut func| {
            assert_eq!(crate::promote::promote_stack_slots(&mut func), 1, "the slot is promoted");
            outcome(target, &*isa, func)
        })
        .collect()
}

fn inlined(text: &str) -> Vec<Function> {
    let mut units: Vec<crate::Unit> = functions(text)
        .into_iter()
        .map(|func| {
            let cranelift_codegen::ir::UserFuncName::User(name) = &func.name else {
                panic!("a user-named test function")
            };
            crate::Unit { id: name.index, func, limit: crate::CALLEE_LIMIT, overlaps: crate::Overlaps::default() }
        })
        .collect();
    let isa = isa(ARM, "speed", &[]);
    crate::inline_bottom_up(&mut units, &*isa, &mut std::collections::HashMap::new());
    units.into_iter().map(|unit| unit.func).collect()
}

fn calls(func: &Function) -> usize {
    func.layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .filter(|&inst| func.dfg.insts[inst].opcode() == cranelift_codegen::ir::Opcode::Call)
        .count()
}

fn a_caller_and_its_reader(caller_memory: &str) -> String {
    format!(
        "
function u0:0(i64, i8) -> i8 {{
    mt0 = memory {caller_memory}
    sig0 = (i64, i8) -> i8
    fn0 = colocated u0:1 sig0

block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(8, 0, 0xff): i8):
    v2 = call fn0(v0, v1)
    return v2
}}

function u0:1(i64, i8) -> i8 {{
    mt0 = memory 0x100

block0(v0 ! mem(mt0, 0, 0): i64, v1 ! range(8, 0, 0xff): i8):
    v2 ! range(64, 0, 0xff) = uextend.i64 v1
    v3 = iadd v0, v2
    brif v1, block1(v3), block2

block2:
    jump block1(v0)

block1(v4 ! mem(mt0, 0, 0xff): i64):
    v5 = load.i8 checked v4
    return v5
}}
"
    )
}

#[test]
fn an_inlined_callee_keeps_its_facts_and_meets_the_callers_memory_where_the_two_agree() {
    for target in TARGETS {
        let isa = isa(target, "none", &[]);
        let alone = functions(&a_caller_and_its_reader("0x100")).remove(1);
        assert_eq!(outcome(target, &*isa, alone), "checks", "the reader alone on {target}");
        for (caller_memory, expected) in [("0x100", "checks"), ("0xff", "UnsupportedBlockparam")] {
            let caller = inlined(&a_caller_and_its_reader(caller_memory)).remove(0);
            assert_eq!(calls(&caller), 0, "the reader is inlined into a caller of {caller_memory} bytes");
            assert_eq!(outcome(target, &*isa, caller), expected, "a caller of {caller_memory} bytes on {target}");
        }
    }
}

#[test]
fn a_claim_moved_onto_a_parameter_never_becomes_one_of_its_axioms() {
    for target in TARGETS {
        let declared = " ! range(64, 0, 0)";
        assert_eq!(promoted_outcomes(target, &promoted_onto_a_parameter(declared)), ["checks"], "on {target}");
        assert_eq!(promoted_outcomes(target, &promoted_onto_a_parameter("")), ["Overflow"], "on {target}");
        let optimized = |text: &str| outcomes_at(target, "speed", text);
        assert_eq!(optimized(&folded_onto_a_parameter(declared)), ["checks"], "on {target}");
        assert_eq!(optimized(&folded_onto_a_parameter("")), ["Overflow"], "on {target}");
    }
}

fn call_result(claim: &str) -> String {
    format!(
        "
function %f0(i64) -> i64 {{
    sig0 = (i64) -> i64
    fn0 = u0:1 sig0
    mt0 = memory 0x10
block0(v0: i64):
    v1{claim} = call fn0(v0)
    return v1
}}
"
    )
}

#[test]
fn a_calls_result_states_no_fact() {
    for target in TARGETS {
        assert_eq!(outcomes(target, &call_result("")), ["checks"], "on {target}");
        assert_eq!(outcomes(target, &call_result(" ! mem(mt0, 0, 0)")), ["UnsupportedFact"], "on {target}");
    }
}

#[test]
fn facts_survive_the_optimizer_and_still_bound_what_they_reach() {
    for target in TARGETS {
        let optimized = |text: &str| outcomes_at(target, "speed", text);
        assert_eq!(optimized(&optimized_load("0x1_0000_0007")), ["checks"; 2], "on {target}");
        assert_eq!(optimized(&optimized_load("0x1_0000_0006")), ["OutOfBounds"; 2], "on {target}");
        assert_eq!(optimized(REDUNDANT_LOADS), ["checks"], "on {target}");
        assert_eq!(optimized(&merged_stores("range(32, 1, 3)")), ["checks"], "on {target}");
        assert_eq!(optimized(&merged_stores("range(32, 2, 3)")), ["InvalidStoredFact"], "on {target}");
    }
}

const ARRAY: &str = "mt0 = array 32 + 8 * v5 at 8 of v1 {
        8: i64 readonly ! range(64, 0, 0x0fff_ffff_ffff_fff0)
    }";

fn whole_array(counter: &str, back: &str) -> String {
    format!(
        "
function %total(i64) -> i64 {{
    {ARRAY}

block0(v1: i64):
    v5 = load.i64 checked v1+8
    v8 = iconst.i64 0
    v9 = icmp sgt v5, v8
    brif v9, block1(v8, v8), block2(v8)

block1(v19: i64, v24{counter}: i64):
    v20 = iconst.i64 3
    v21 = ishl v24, v20
    v25 = iconst.i64 32
    v22 = iadd v1, v25
    v23 = iadd v22, v21
    v28 = load.i64 checked v23
    v29 = iadd v19, v28
    v26 = iconst.i64 1
    v30 = iadd v24, v26
    v31 = icmp {back} v30, v5
    brif v31, block1(v29, v30), block2(v29)

block2(v40: i64):
    return v40
}}
"
    )
}

#[test]
fn a_loop_up_to_its_arrays_own_length_reads_inside_it_and_one_element_more_does_not() {
    for target in TARGETS {
        let checked = |counter: &str, back: &str| outcomes(target, &whole_array(counter, back));
        assert_eq!(checked(" ! dynamic_range(64, 0, v5-1)", "slt"), ["checks"], "on {target}");
        assert_eq!(checked(" ! dynamic_range(64, 0, v5)", "slt"), ["OutOfBounds"], "the counter claiming one more, on {target}");
        assert_eq!(checked(" ! dynamic_range(64, 0, v5-1)", "sle"), ["UnsupportedBlockparam"], "a back edge running one further, on {target}");
        assert_eq!(checked("", "slt"), ["OutOfBounds"], "a counter with no bound, on {target}");
    }
}

fn counted(step: i64) -> String {
    format!(
        "
function %count(i64) -> i64 {{
block0(v0: i64):
    v1 = iconst.i64 0
    v2 = icmp sgt v0, v1
    brif v2, block1(v1), block2

block1(v3 ! dynamic_range(64, 0, v0-1): i64):
    v4 = iconst.i64 {step}
    v5 = iadd v3, v4
    v6 = icmp slt v5, v0
    brif v6, block1(v5), block2

block2:
    return v1
}}
"
    )
}

#[test]
fn a_counter_under_a_limit_of_any_size_steps_by_one_without_wrapping_and_by_two_may_wrap() {
    for target in TARGETS {
        assert_eq!(outcomes(target, &counted(1)), ["checks"], "a step of one, on {target}");
        assert_eq!(outcomes(target, &counted(2)), ["UnsupportedBlockparam"], "a step of two, on {target}");
    }
}

fn versioned(precheck: &str) -> String {
    format!(
        "
function %part(i64, i64) -> i64 {{
    {ARRAY}

block0(v1: i64, v2: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 {precheck}
    v7 = iadd v5, v6
    v14 = icmp sle v2, v7
    brif v14, block3, block4

block3:
    v96 = iconst.i64 0
    v97 = icmp sgt v2, v96
    brif v97, block6(v96, v96), block7(v96)

block6(v16: i64, v21 ! dynamic_range(64, 0, v2-1): i64):
    v100 = iconst.i64 3
    v23 = ishl v21, v100
    v98 = iconst.i64 32
    v99 = iadd v1, v98
    v24 = iadd v99, v23
    v25 = load.i64 checked v24
    v26 = iadd v16, v25
    v101 = iconst.i64 1
    v40 = iadd v21, v101
    v41 = icmp slt v40, v2
    brif v41, block6(v26, v40), block7(v26)

block7(v74: i64):
    return v74

block4:
    v9 = iconst.i64 0
    return v9
}}
"
    )
}

#[test]
fn a_fast_copy_reads_inside_its_array_under_the_versioning_precheck_and_not_past_a_looser_one() {
    for target in TARGETS {
        assert_eq!(outcomes(target, &versioned("0")), ["checks"], "n <= len, on {target}");
        assert_eq!(outcomes(target, &versioned("1")), ["OutOfBounds"], "n <= len + 1, on {target}");
    }
}

fn first_element(length: &str, guard: &str, second: &str) -> String {
    format!(
        "
function %first(i64, i64) -> i64 {{
    mt0 = array 32 + 8 * {length} at 8 of v1 {{
        8: i64 readonly ! range(64, 0, 0x0fff_ffff_ffff_fff0)
    }}
    mt1 = struct 8 {{ 0: i64 readonly{second} }}

block0(v1: i64, v2: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 0
    v7 = icmp {guard} v5, v6
    brif v7, block1, block2

block1:
    v8 = load.i64 checked v1+32
    return v8

block2:
    return v2
}}
"
    )
}

#[test]
fn an_arrays_length_is_the_load_of_its_own_length_field_and_a_read_needs_a_guard_that_covers_it() {
    for target in TARGETS {
        let read = |length: &str, guard: &str, second: &str| outcomes(target, &first_element(length, guard, second));
        assert_eq!(read("v5", "sgt", ""), ["checks"], "the first element under len > 0, on {target}");
        assert_eq!(read("v5", "sge", ""), ["OutOfBounds"], "the first element under len >= 0, on {target}");
        assert_eq!(read("v2", "sgt", ""), ["UnsupportedFact"], "a length that is a parameter, on {target}");
        assert_eq!(read("v5", "sgt", " ! mem(mt0, 0, 0)"), ["UnsupportedFact"], "a field naming the array, on {target}");
    }
}

#[test]
fn an_array_is_reached_only_through_the_pointer_its_type_names() {
    let named = "
function %two(i64, i64) -> i64 {
    mt0 = array 32 + 8 * v5 at 8 of v1 {
        8: i64 readonly ! range(64, 0, 0x0fff_ffff_ffff_fff0)
    }

block0(v1: i64, v2: i64):
    v5 = load.i64 checked v1+8
    return v5
}
";
    let claimed = named.replace("block0(v1: i64, v2: i64)", "block0(v1: i64, v2 ! mem(mt0, 0, 0): i64)");
    let twice = named.replace(
        "    }\n\nblock0",
        "    }\n    mt1 = array 32 + 8 * v5 at 8 of v1 {\n        8: i64 readonly ! range(64, 0, 0x0fff_ffff_ffff_fff0)\n    }\n\nblock0",
    );
    for target in TARGETS {
        assert_eq!(outcomes(target, named), ["checks"], "the pointer the type names, on {target}");
        assert_eq!(outcomes(target, &claimed), ["UnsupportedFact"], "a parameter claiming the array, on {target}");
        assert_eq!(outcomes(target, &twice), ["UnsupportedFact"], "one pointer named by two arrays, on {target}");
    }
}

fn walked(header: &str) -> String {
    format!(
        "
function %walk(i64) -> i64 {{
    mt0 = array 32 + 8 * v5 at 8 of v1 {{
        8: i64 readonly ! range(64, 0, 0x0fff_ffff_ffff_fff0)
    }}

block0(v0: i64):
    jump block1(v0)

{header}
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 0
    v7 = icmp sgt v5, v6
    brif v7, block2, block3

block2:
    v8 = load.i64 checked v1+32
    jump block1(v8)

block3:
    return v6
}}
"
    )
}

const CARRIED: &str = "
function %carry(i64, i64) -> i64 {
    mt0 = array 32 + 8 * v5 at 8 of v1 {
        8: i64 readonly ! range(64, 0, 0x0fff_ffff_ffff_fff0)
    }

block0(v0: i64, v2: i64):
    v3 = iconst.i64 0
    jump block1(v0, v3)

block1(v1: i64, v12 ! dynamic_mem(mt0, 8*v2+0x20, 8*v2+0x20, nullable): i64):
    v5 = load.i64 checked v1+8
    v14 = iconst.i64 3
    v16 = ishl v2, v14
    v18 = iconst.i64 32
    v17 = iadd v1, v18
    v15 = iadd v17, v16
    v7 = icmp ult v2, v5
    brif v7, block2, block3

block2:
    v13 = load.i64 checked v12
    v8 = load.i64 checked v1+32
    jump block1(v8, v15)

block3:
    v9 = load.i64 v1
    jump block1(v9, v15)
}
";

#[test]
fn an_arrays_pointer_can_be_loaded_or_passed_round_a_loop_unless_the_loop_carries_a_pointer_into_it() {
    let loaded = walked("block1(v10: i64):\n    v1 = load.i64 v10");
    let passed = walked("block1(v1: i64):");
    for target in TARGETS {
        assert_eq!(outcomes(target, &loaded), ["checks"], "a pointer loaded on each pass, on {target}");
        assert_eq!(outcomes(target, &passed), ["checks"], "a pointer passed on each pass, on {target}");
        assert_eq!(outcomes(target, CARRIED), ["OutOfBounds"], "a read through the last pass's pointer, which may be null, on {target}");
    }
}

fn added(pointer: &str) -> String {
    format!(
        "
function %added(i64, i64) -> i64 {{
    mt0 = struct 8 {{ 0: i64 }}

block0(v0 ! {pointer}: i64, v1 ! range(64, 0, 0): i64):
    v2 ! mem(mt0, 0, 0) = iadd v0, v1
    v3 = load.i64 checked v2
    return v3
}}
"
    )
}

fn passed_on(from: &str, to: &str) -> String {
    format!(
        "
function %passed(i64, i64, i64) -> i64 {{
    mt0 = struct 8 {{ 0: i64 }}

block0(v0 ! {from}: i64, v5 ! {from}: i64, v6: i64):
    brif v6, block1, block2

block1:
    jump block3(v0)

block2:
    jump block3(v5)

block3(v1 ! {to}: i64):
    return v1
}}
"
    )
}

#[test]
fn a_pointer_that_may_be_null_never_passes_for_one_that_cannot() {
    let (sure, maybe) = ("mem(mt0, 0, 0)", "mem(mt0, 0, 0, nullable)");
    for target in TARGETS {
        assert_eq!(outcomes(target, &added(sure)), ["checks"], "a pointer plus zero, on {target}");
        assert_eq!(outcomes(target, &added(maybe)), ["OutOfBounds"], "a maybe-null pointer plus zero, on {target}");
        assert_eq!(outcomes(target, &passed_on(sure, maybe)), ["checks"], "a pointer where null is allowed, on {target}");
        assert_eq!(outcomes(target, &passed_on(maybe, sure)), ["UnsupportedBlockparam"], "a maybe-null pointer where it is not, on {target}");
    }
}

fn two_arrays(second_bound: &str) -> String {
    format!(
        "
function %dot(i64, i64, i64) -> i64 {{
    mt0 = array 32 + 8 * v7 at 8 of v1 {{
        8: i64 readonly ! range(64, 0, 0x0fff_ffff_ffff_fff0)
    }}
    mt1 = array 32 + 8 * v10 at 8 of v2 {{
        8: i64 readonly ! range(64, 0, 0x0fff_ffff_ffff_fff0)
    }}

block0(v1: i64, v2: i64, v3: i64):
    v7 = load.i64 checked v1+8
    v10 = load.i64 checked v2+8
    v18 = icmp sle v3, v7
    v21 = icmp sle v3, {second_bound}
    v22 = band v18, v21
    brif v22, block3, block4

block3:
    v92 = iconst.i64 0
    v93 = icmp sgt v3, v92
    brif v93, block6(v92, v92), block7(v92)

block6(v24: i64, v29 ! dynamic_range(64, 0, v3-1): i64):
    v30 = iconst.i64 3
    v31 = ishl v29, v30
    v32 = iconst.i64 32
    v33 = iadd v1, v32
    v34 = iadd v33, v31
    v35 = load.i64 checked v34
    v36 = iadd v2, v32
    v37 = iadd v36, v31
    v38 = load.i64 checked v37
    v39 = imul v35, v38
    v40 = iadd v24, v39
    v41 = iconst.i64 1
    v42 = iadd v29, v41
    v43 = icmp slt v42, v3
    brif v43, block6(v40, v42), block7(v40)

block7(v74: i64):
    return v74

block4:
    v9 = iconst.i64 0
    return v9
}}
"
    )
}

#[test]
fn a_fast_copy_over_two_arrays_reads_both_under_both_prechecks_and_not_under_the_first_alone() {
    assert_eq!(outcomes(ARM, &two_arrays("v10")), ["checks"], "both arrays' lengths prechecked");
    assert_eq!(outcomes(ARM, &two_arrays("v7")), ["OutOfBounds"], "the first array's length prechecked twice");
    assert_eq!(outcomes(X64, &two_arrays("v10")), ["OutOfBounds"], "x64 reads no comparison from a setcc");
}

fn guarded_read(stride: u32, size: u32, low: i64, past: i64, offset: i64) -> String {
    let ty = format!("i{}", size * 8);
    let shift = stride.trailing_zeros();
    format!(
        "
function %read(i64, i64) -> {ty} {{
    mt0 = array 32 + {stride} * v5 at 8 of v1 {{
        8: i64 readonly ! range(64, 0, 0x0fff_ffff_ffff_fff0)
    }}

block0(v1: i64, v2: i64):
    v5 = load.i64 checked v1+8
    v3 = iconst.i64 {low}
    v6 = icmp sge v2, v3
    brif v6, block1, block3

block1:
    v4 = iconst.i64 {past}
    v7 = iadd v5, v4
    v8 = icmp sle v2, v7
    brif v8, block2, block3

block2:
    v20 = iconst.i64 {shift}
    v9 = ishl v2, v20
    v21 = iconst.i64 {offset}
    v10 = iadd v1, v21
    v11 = iadd v10, v9
    v12 = load.{ty} checked v11
    return v12

block3:
    v13 = iconst.{ty} 0
    return v13
}}
"
    )
}

#[test]
fn a_guarded_read_checks_exactly_when_every_index_the_guards_allow_lands_in_the_payload() {
    const HEADER: i64 = 32;
    let mut wrong = Vec::new();
    for target in TARGETS {
        let isa = isa(target, "none", &[]);
        for stride in [1u32, 2, 4, 8] {
            for size in [1u32, 2, 4, 8] {
                for low in -1..=1 {
                    for past in -2..=1 {
                        for offset in HEADER - 8..=HEADER + 8 {
                            let stride_i = i64::from(stride);
                            let inside = stride_i * low + offset >= HEADER
                                && stride_i * past + offset + i64::from(size) <= HEADER;
                            let wanted = if inside { "checks" } else { "OutOfBounds" };
                            let text = guarded_read(stride, size, low, past, offset);
                            let got: Vec<String> = functions(&text).into_iter().map(|func| outcome(target, &*isa, func)).collect();
                            if got != [wanted] {
                                wrong.push((target, stride, size, low, past, offset, got));
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(wrong.first(), None, "{} of the reads differ from brute force", wrong.len());
}
