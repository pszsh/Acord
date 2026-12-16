use std::any::Any;
use std::cell::Cell;
use std::sync::Once;

use crate::structure::{Check, Tests, GrowthId, Step};
use crate::score::{award, depth, SEED};

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Verdict {
    Passed,
    Failed(String),
    Rejected(String),
}

impl Verdict {
    pub fn passed(&self) -> bool {
        *self == Verdict::Passed
    }

    pub fn label(&self) -> &'static str {
        match self {
            Verdict::Passed => "passed",
            Verdict::Failed(_) => "failed",
            Verdict::Rejected(_) => "rejected",
        }
    }

    pub fn why(&self) -> &str {
        match self {
            Verdict::Passed => "",
            Verdict::Failed(why) | Verdict::Rejected(why) => why,
        }
    }
}

pub struct Report {
    pub steps: Vec<(Step, Verdict)>,
    pub broke: Vec<Vec<String>>,
    pub growths: Vec<Option<Verdict>>,
    pub connectors: Vec<Option<Verdict>>,
    pub credit: f64,
    pub not_run: usize,
    pub highest: usize,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.not_run == 0 && self.steps.iter().all(|(_, v)| v.passed())
    }

    pub fn verdict(&self, growth: GrowthId) -> Option<&Verdict> {
        self.growths[growth.0].as_ref()
    }

    pub fn tally(&self) -> [usize; 3] {
        let mut counts = [0usize; 3];
        for (_, verdict) in &self.steps {
            counts[match verdict {
                Verdict::Passed => 0,
                Verdict::Failed(_) => 1,
                Verdict::Rejected(_) => 2,
            }] += 1;
        }
        counts
    }
}

thread_local! {
    static EXPECTING: Cell<bool> = const { Cell::new(false) };
}

fn hush_expected_panics() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if cfg!(panic = "unwind") && EXPECTING.with(Cell::get) {
                return;
            }
            previous(info);
        }));
    });
}

fn attempt(check: &Check) -> Result<(), String> {
    hush_expected_panics();
    let outer = EXPECTING.with(|e| e.replace(true));
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check()));
    EXPECTING.with(|e| e.set(outer));
    match outcome {
        Ok(outcome) => outcome,
        Err(payload) => Err(panic_message(&*payload)),
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        return (*s).to_string();
    }
    if let Some(s) = payload.downcast_ref::<String>() {
        return s.clone();
    }
    "Box<dyn Any>".to_string()
}

fn judge(passing: &Check, failing: &[Check], whose: &str) -> (Verdict, Vec<String>) {
    if let Err(why) = attempt(passing) {
        return (Verdict::Failed(why), Vec::new());
    }
    let mut broke = Vec::new();
    for breaking in failing {
        match attempt(breaking) {
            Err(why) => broke.push(why),
            Ok(()) => {
                return (
                    Verdict::Rejected(format!("the breaking case for {whose} passed, so there is nothing {whose} could get wrong")),
                    broke,
                );
            }
        }
    }
    (Verdict::Passed, broke)
}

fn chains(tests: &Tests) -> Vec<Vec<usize>> {
    let growths = tests.growths.len();
    let mut owner: Vec<usize> = (0..growths + tests.connectors.len()).collect();
    fn root(owner: &mut [usize], mut i: usize) -> usize {
        while owner[i] != i {
            owner[i] = owner[owner[i]];
            i = owner[i];
        }
        i
    }
    let join = |owner: &mut [usize], a: usize, b: usize| {
        let (a, b) = (root(owner, a), root(owner, b));
        owner[a] = b;
    };
    for (g, growth) in tests.growths.iter().enumerate() {
        if let Some(c) = tests.nodes[growth.host].grown_by {
            join(&mut owner, g, growths + c);
        }
        if let Some(on) = growth.on {
            join(&mut owner, g, on);
        }
    }
    for (c, connector) in tests.connectors.iter().enumerate() {
        for joined in &connector.joins {
            for g in &joined.growths {
                join(&mut owner, growths + c, *g);
            }
            if let Some(made_by) = joined.made_by {
                join(&mut owner, growths + c, growths + made_by);
            }
        }
    }

    let mut chains: Vec<Vec<usize>> = Vec::new();
    let mut seen: Vec<Option<usize>> = vec![None; owner.len()];
    for (at, step) in tests.order.iter().enumerate() {
        let node = match *step {
            Step::Growth(g) => g,
            Step::Connector(c) => growths + c,
        };
        let chain = root(&mut owner, node);
        match seen[chain] {
            Some(existing) => chains[existing].push(at),
            None => {
                seen[chain] = Some(chains.len());
                chains.push(vec![at]);
            }
        }
    }
    chains
}

fn walk(tests: &Tests, chain: &[usize]) -> Vec<(usize, Verdict, Vec<String>)> {
    let mut growth_passed = vec![false; tests.growths.len()];
    let mut connector_passed = vec![false; tests.connectors.len()];
    let mut out = Vec::new();
    for at in chain {
        let verdict = match tests.order[*at] {
            Step::Growth(g) => {
                let growth = &tests.growths[g];
                match tests.nodes[growth.host].grown_by {
                    Some(c) if !connector_passed[c] => continue,
                    _ => {}
                }
                if growth.on.is_some_and(|on| !growth_passed[on]) {
                    continue;
                }
                let judged = judge(&growth.passing, &growth.failing, &growth.name);
                growth_passed[g] = judged.0.passed();
                judged
            }
            Step::Connector(c) => {
                let connector = &tests.connectors[c];
                let ready = connector.joins.iter().all(|j| {
                    j.growths.iter().all(|g| growth_passed[*g])
                        && j.made_by.is_none_or(|m| connector_passed[m])
                });
                if !ready {
                    continue;
                }
                let judged = match attempt(&connector.passing) {
                    Err(why) => (Verdict::Failed(why), Vec::new()),
                    Ok(()) => {
                        let mut broke = Vec::new();
                        let mut verdict = Verdict::Passed;
                        for (joined, failing) in connector.joins.iter().zip(&connector.failing) {
                            let whose = format!("{} on {}", joined.label, connector.name);
                            match attempt(failing) {
                                Err(why) => broke.push(why),
                                Ok(()) => {
                                    verdict = Verdict::Rejected(format!(
                                        "the breaking case for {whose} passed, so there is nothing {whose} could get wrong"
                                    ));
                                    break;
                                }
                            }
                        }
                        (verdict, broke)
                    }
                };
                connector_passed[c] = judged.0.passed();
                judged
            }
        };
        let (verdict, broke) = verdict;
        out.push((*at, verdict, broke));
    }
    out
}

pub fn run(tests: &Tests) -> Report {
    let chains = chains(tests);
    let mut ran: Vec<(usize, Verdict, Vec<String>)> = std::thread::scope(|scope| {
        let handles: Vec<_> =
            chains.iter().map(|chain| scope.spawn(move || walk(tests, chain))).collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("every check is caught, so a chain never unwinds"))
            .collect()
    });
    ran.sort_by_key(|(at, _, _)| *at);

    let mut growths = vec![None; tests.growths.len()];
    let mut connectors = vec![None; tests.connectors.len()];
    let mut steps = Vec::with_capacity(ran.len());
    let mut broke = Vec::with_capacity(ran.len());
    for (at, verdict, why) in ran {
        broke.push(why);
        match tests.order[at] {
            Step::Growth(g) => growths[g] = Some(verdict.clone()),
            Step::Connector(c) => connectors[c] = Some(verdict.clone()),
        }
        steps.push((tests.order[at], verdict));
    }

    let mut credit = tests.seeds() as f64 * SEED;
    let mut highest = 0usize;
    for (g, verdict) in growths.iter().enumerate() {
        if verdict.as_ref().is_some_and(Verdict::passed) {
            let level = tests.nodes[tests.growths[g].host].level;
            credit += award(level);
            highest = highest.max(level);
        }
    }
    for (c, verdict) in connectors.iter().enumerate() {
        if verdict.as_ref().is_some_and(Verdict::passed) {
            credit += tests.connectors[c].credit();
            highest = highest.max(tests.nodes[tests.connectors[c].produces].level);
        }
    }

    let not_run = tests.order.len() - steps.len();
    Report { steps, broke, growths, connectors, credit, not_run, highest }
}

fn settle(n: f64) -> f64 {
    let whole = n.round();
    if whole == 0.0 { 0.0 } else { whole }
}

pub fn render(tests: &Tests, report: &Report, debt: f64) -> String {
    let mut out = String::new();
    for ((step, verdict), broke) in report.steps.iter().zip(&report.broke) {
        let name = match *step {
            Step::Growth(g) => &tests.growths[g].name,
            Step::Connector(c) => &tests.connectors[c].name,
        };
        out.push_str(&format!("{:<7} {:<52} {}", tests.kind_of(*step).name(), name, verdict.label()));
        let told = verdict.why();
        if !told.is_empty() {
            out.push_str(&format!("  {told}"));
        }
        out.push('\n');
        for why in broke {
            out.push_str(&format!("        broke: {}\n", why.replace('\n', "\n               ")));
        }
    }
    let [passed, failed, rejected] = report.tally();
    out.push_str(&format!(
        "\nresult: {}. {passed} passed; {failed} failed; {rejected} rejected; {} not run\n",
        if report.ok() { "ok" } else { "failed" },
        report.not_run,
    ));
    if report.ok() {
        out.push_str(&format!(
            "score: {:.0} | {:.0} | {:.0}, {}\n",
            settle(-debt),
            settle(report.credit),
            settle(report.credit - debt),
            depth(report.highest),
        ));
    }
    out
}
