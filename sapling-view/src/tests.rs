fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted {
        return Ok(());
    }
    Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
}

mod noting {
    use super::is;
    use sapling_plot::session::{Entry, Walked};

    fn entry(claim: &str, verdict: &str, reason: &str) -> Entry {
        Entry {
            seed: "envelope_stages".to_string(),
            claim: claim.to_string(),
            breaks: format!("{claim}_is_not"),
            source: "one.rs".to_string(),
            line: 12,
            verdict: verdict.to_string(),
            reason: reason.to_string(),
            text: "fn a() -> Result<(), String> { Ok(()) }\n\nfn b() -> Result<(), String> { Ok(()) }".to_string(),
        }
    }

    fn walked(e: &Entry) -> Walked {
        Walked {
            note: std::path::PathBuf::from("001.md"),
            source: e.source.clone(),
            verdict: e.verdict.clone(),
            claim: e.claim.clone(),
            seed: e.seed.clone(),
            reason: e.reason.clone(),
        }
    }

    fn read(entries: &[Entry]) -> Doc {
        let walked: Vec<Walked> = entries.iter().map(walked).collect();
        match crate::hook::reported(&walked) {
            Ok(results) => Doc { results: vec![results], errors: Vec::new() },
            Err(errors) => Doc { results: Vec::new(), errors: vec![errors] },
        }
    }

    pub struct Doc {
        pub results: Vec<String>,
        pub errors: Vec<String>,
    }

    #[test]
    fn a_note_is_the_test_and_the_line_that_evaluates_it() {
        let note = entry("widens", "passed", "").note();
        is(note, "fn a() -> Result<(), String> { Ok(()) }\n\nfn b() -> Result<(), String> { Ok(()) }\n\n/= test\n".to_string(), "the whole note")
            .expect("a test is written and then evaluated, so the page carries the code and the line that runs it and nothing else");

        let carried = sapling_plot::session::block(&entry("widens", "passed", "").note());
        is(carried, Some("fn a() -> Result<(), String> { Ok(()) }\n\nfn b() -> Result<(), String> { Ok(()) }".to_string()), "what the note holds above the eval line")
            .expect("that is what gets written back to the real source, so it holds the pair exactly");
    }

    mod from_a_note_is_the_test_and_the_line_that_evaluates_it {
        use super::*;

        #[test]
        fn evaluating_a_note_reports_the_verdict_of_the_test_it_carries() {
            let settled = read(&[entry("widens", "passed", "")]);
            is(settled.results, vec!["widens  passed".to_string()], "a test that passed")
                .expect("`/= test` is what puts a verdict on the page, so a settled test reads back as its own result");
            is(settled.errors, Vec::<String>::new(), "and what it raised")
                .expect("a passed test is not an error, so nothing is flagged beside it");

            let refused = read(&[entry("widens", "rejected", "the breaking case passed")]);
            is(refused.results, Vec::<String>::new(), "a test that did not pass")
                .expect("an unsettled verdict is not an ordinary result");
            is(
                refused.errors,
                vec!["widens  rejected  the breaking case passed".to_string()],
                "what it raised instead",
            )
            .expect("it comes out as an error so it lands as the flagged output that double clicking extends");
        }

        #[test]
        fn one_note_reports_every_test_it_was_given() {
            let both = read(&[
                entry("widens", "passed", ""),
                entry("narrows", "failed", "got 3, wanted 6"),
            ]);
            is(
                both.errors,
                vec!["widens  passed\nnarrows  failed  got 3, wanted 6".to_string()],
                "two tests on one page",
            )
            .expect("`test` is tied to the tests rather than to one of them, so a page holding several reports all of them together");

            let alone = read(&[entry("widens", "passed", "")]);
            is(alone.errors.len(), 0, "the same page holding only a settled test")
                .expect("every test passing is what decides it is not an error, so one unsettled test among them is what flags the group");
        }
    }
}

mod treeing {
    use super::is;
    use sapling_plot::session::Walked;
    use acord_core::tree::{Lead, Role, Tree, TreeNode};

    fn reasoned(seed: &str, claim: &str, verdict: &str, reason: &str) -> Walked {
        Walked {
            note: std::path::PathBuf::from("001.md"),
            source: "one.rs".to_string(),
            verdict: verdict.to_string(),
            claim: claim.to_string(),
            seed: seed.to_string(),
            reason: reason.to_string(),
        }
    }

    fn grown(seed: &str, claim: &str, verdict: &str) -> Walked {
        reasoned(seed, claim, verdict, "")
    }

    fn drawn(plot: Vec<Walked>) -> Tree {
        crate::hook::plotted(&plot, &[])
    }

    fn tips(nodes: Vec<TreeNode>) -> Tree {
        Tree { nodes, lead: Lead::Tips }
    }

    fn joins(tree: &Tree) -> Vec<(String, String)> {
        let claim = |i: usize| tree.nodes[i].label.split('\n').next().unwrap_or("").to_string();
        let mut out: Vec<(String, String)> = tree
            .nodes
            .iter()
            .enumerate()
            .flat_map(|(from, n)| n.links.iter().map(move |&to| (from, to)))
            .map(|(from, to)| (claim(from), claim(to)))
            .collect();
        out.sort();
        out
    }

    fn growth(label: &str, role: Role, verdict: &str) -> TreeNode {
        let claim = label.split('\n').next().unwrap_or(label).to_string();
        TreeNode::new(label)
            .role(role)
            .badge(verdict)
            .on_click(acord_core::tree::Act::new("centre", vec![claim.clone()]))
            .on_double(acord_core::tree::Act::new("single", vec![claim]))
    }

    #[test]
    fn the_plot_draws_every_test_as_a_node_of_the_diagram() {
        let drawn_as = drawn(vec![
            grown("widen", "widening_three_gives_six", "passed"),
            grown("widen", "widening_none_gives_none", "failed"),
            grown("narrow", "narrowing_six_gives_three", "passed"),
        ]);

        is(
            drawn_as,
            tips(vec![
                growth("narrowing_six_gives_three", Role::Good, "passed"),
                growth("widening_none_gives_none", Role::Bad, "failed"),
                growth("widening_three_gives_six", Role::Good, "passed"),
            ]),
            "the diagram the renderer is handed",
        )
        .expect("every test is a node saying how it came out, and tests joined by nothing are all tips");

        let flat = drawn(Vec::new());
        is(flat, tips(Vec::new()), "a plot with nothing planted")
            .expect("an empty plot draws an empty tree, so what is in it is what puts nodes there");
    }

    mod from_the_plot_draws_every_test_as_a_node_of_the_diagram {
        use super::*;

        #[test]
        fn the_open_documents_are_marked_in_the_tree() {
            let plot = vec![
                grown("widen", "widening_three_gives_six", "passed"),
                grown("widen", "widening_none_gives_none", "passed"),
            ];
            let marks = |open: Vec<String>| {
                let tree = crate::hook::plotted(&plot, &open);
                tree.nodes.iter().map(|n| n.marked).collect::<Vec<_>>()
            };

            is(marks(vec!["widening_three_gives_six".into()]), vec![false, true], "one of two tests open")
                .expect("the open one is marked and its neighbour is not, so the tree says where the reader is");

            is(marks(Vec::new()), vec![false, false], "nothing open")
                .expect("with nothing open nothing is marked, so the mark is the host's word and not the tree's");
        }

        #[test]
        fn the_sequence_walks_the_diagram_tier_by_tier() {
            let ran = vec![
                grown("they_undo_each_other", "undoing_twice_is_undoing_once", "passed"),
                grown("widen", "widening_three_gives_six", "passed"),
                grown("widen + narrow", "they_undo_each_other", "passed"),
                grown("narrow", "narrowing_six_gives_three", "passed"),
            ];
            let claims = |plot: &[Walked]| {
                crate::hook::sequence(plot).into_iter().map(|w| w.claim).collect::<Vec<_>>()
            };
            let tree = drawn(ran.clone());
            let drawn_order: Vec<String> =
                tree.tiers().into_iter().flatten().map(|i| tree.nodes[i].label.clone()).collect();

            is(claims(&ran), drawn_order.clone(), "the sequence against the diagram's own tiers")
                .expect("the window walks the documents in the order the diagram shows them");
            is(
                drawn_order,
                vec![
                    "narrowing_six_gives_three".to_string(),
                    "widening_three_gives_six".to_string(),
                    "they_undo_each_other".to_string(),
                    "undoing_twice_is_undoing_once".to_string(),
                ],
                "the order itself",
            )
            .expect("the two tips first, then the join of them, then the test grown on the join");

            let mut reversed = ran.clone();
            reversed.reverse();
            is(claims(&reversed), claims(&ran), "the same plot, run in the opposite order")
                .expect("the order the harness ran them in does not reach the sequence, only the tree does");
        }

        #[test]
        fn a_join_is_linked_from_everything_it_joins_and_to_what_grows_on_it() {
            let drawn_as = drawn(vec![
                grown("widen", "widening_three_gives_six", "passed"),
                grown("narrow", "narrowing_six_gives_three", "passed"),
                grown("widen + narrow", "they_undo_each_other", "passed"),
                grown("they_undo_each_other", "undoing_twice_is_undoing_once", "passed"),
            ]);
            is(
                joins(&drawn_as),
                vec![
                    ("narrowing_six_gives_three".to_string(), "they_undo_each_other".to_string()),
                    ("they_undo_each_other".to_string(), "undoing_twice_is_undoing_once".to_string()),
                    ("widening_three_gives_six".to_string(), "they_undo_each_other".to_string()),
                ],
                "a join across two seeds with a test grown on it",
            )
            .expect("each test on a joined seed leads into the join, and the join leads into what grew on it");

            let leaf_only = drawn(vec![
                grown("widen", "widening_three_gives_six", "passed"),
                grown("widen", "they_undo_each_other", "passed"),
            ]);
            is(joins(&leaf_only), vec![], "the same test rooted on one seed")
                .expect("rooting it on one seed makes it a tip beside the other, so the joined names are what link");
        }

        #[test]
        fn a_growth_that_did_not_pass_carries_its_reason_under_its_name() {
            let drawn_as = drawn(vec![reasoned(
                "widen",
                "widening_is_doubling",
                "rejected",
                "the breaking case passed",
            )]);
            is(
                drawn_as,
                tips(vec![growth("widening_is_doubling\nthe breaking case passed", Role::Warning, "rejected")]),
                "a rejected growth",
            )
            .expect("a breaking case that passed is a warning, and the reason it gave is the line under its name");

            let drawn_as = drawn(vec![grown("widen", "widening_is_doubling", "not run")]);
            is(
                drawn_as,
                tips(vec![growth("widening_is_doubling", Role::Muted, "not run")]),
                "a growth that never ran",
            )
            .expect("with no reason given there is no second line, and a growth that never ran is muted");
        }
    }
}
