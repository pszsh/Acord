use crate::surface::{Surface, Visibility};
use crate::SourceFile;

fn scan(src: &str, publishable: bool) -> Surface {
    let files = vec![SourceFile {
        module: "one.rs".to_string(),
        text: src.to_string(),
        publishable,
    }];
    Surface::scan(&files).expect("the rust grammar parses the source it is given")
}

fn visibility_of(src: &str, publishable: bool, name: &str) -> Result<Visibility, String> {
    let s = scan(src, publishable);
    match s.items.iter().find(|i| i.name == name) {
        Some(i) => Ok(i.visibility),
        None => Err(format!("`{name}` is not among {:?}", names(&s))),
    }
}

fn names(s: &Surface) -> Vec<&str> {
    s.items.iter().map(|i| i.name.as_str()).collect()
}

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted {
        return Ok(());
    }
    Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
}

fn sites(src: &str, key: &str) -> usize {
    scan(src, true).reach().get(key).map(|r| r.sites).unwrap_or(0)
}

mod scan {
    use super::*;

    #[test]
    fn an_item_carries_the_visibility_its_source_declares() {
        is(visibility_of("pub fn f() {}", true, "f"), Ok(Visibility::Public), "pub fn")
            .expect("a published crate's `pub fn` is reachable from outside it");

        is(visibility_of("fn f() {}", true, "f"), Ok(Visibility::File), "bare fn")
            .expect("without `pub` nothing outside the file can reach it");
    }

    mod from_an_item_carries_the_visibility_its_source_declares {
        use super::*;

        #[test]
        fn a_crate_nobody_can_depend_on_has_no_public_surface() {
            is(visibility_of("pub fn f() {}", false, "f"), Ok(Visibility::Crate), "unpublishable")
                .expect("`publish = false` means `pub` is organisation, not API");

            is(visibility_of("pub fn f() {}", true, "f"), Ok(Visibility::Public), "publishable")
                .expect("the same source in a publishable crate is API, so the flag is what decides");
        }

        #[test]
        fn an_abi_export_is_not_reachable_as_rust() {
            is(
                visibility_of("pub extern \"C\" fn f() {}", true, "f"),
                Ok(Visibility::Crate),
                "extern C",
            )
            .expect("a C symbol is co-versioned with the shell that links it, not open to strangers");

            is(visibility_of("pub fn f() {}", true, "f"), Ok(Visibility::Public), "plain pub")
                .expect("drop the ABI and the very same item becomes public surface again");
        }

        #[test]
        fn a_test_module_is_not_part_of_the_program() {
            let hidden = scan("#[cfg(test)]\nmod t {\n    pub fn helper() {}\n}\n", true);
            is(names(&hidden), Vec::<&str>::new(), "cfg(test) module")
                .expect("a test-gated module ships nothing, so it owes nothing");

            let shipped = scan("mod t {\n    pub fn helper() {}\n}\n", true);
            is(names(&shipped), vec!["helper"], "plain module")
                .expect("the same module without the gate does ship, so the gate is load-bearing");
        }
    }

    #[test]
    fn a_call_counts_only_where_it_lands_on_something_we_implement() {
        let src = "pub struct Foo;\nimpl Foo {\n    pub fn bar(&self) {}\n}\nfn go() {\n    Foo::bar();\n}\n";
        is(sites(src, "Foo::bar"), 1, "resolved call")
            .expect("a call through a type we own resolves onto that type's method");

        let foreign = "pub struct Foo;\nimpl Foo {\n    pub fn bar(&self) {}\n}\nfn go() {\n    Zed::bar();\n}\n";
        is(sites(foreign, "Foo::bar"), 0, "foreign receiver")
            .expect("the same method name on a type we do not own is not ours to count");
    }

    mod from_a_call_counts_only_where_it_lands_on_something_we_implement {
        use super::*;

        #[test]
        fn a_receiver_is_followed_through_the_binding_that_named_its_type() {
            let typed = "pub struct Foo;\nimpl Foo {\n    pub fn bar(&self) {}\n}\nfn go() {\n    let x: Foo = Foo;\n    x.bar();\n}\n";
            is(sites(typed, "Foo::bar"), 1, "typed binding")
                .expect("a `let` that names the type ties the receiver to it");

            let untyped = "pub struct Foo;\nimpl Foo {\n    pub fn bar(&self) {}\n}\nfn go(x: u8) {\n    x.bar();\n}\n";
            is(sites(untyped, "Foo::bar"), 0, "receiver of another type")
                .expect("a receiver that is something else entirely contributes nothing");
        }

        #[test]
        fn a_field_receiver_is_followed_through_the_struct_that_declared_it() {
            let via_field = "pub struct Foo;\nimpl Foo {\n    pub fn bar(&self) {}\n}\npub struct Holder {\n    inner: Foo,\n}\nimpl Holder {\n    fn go(&self) {\n        self.inner.bar();\n    }\n}\n";
            is(sites(via_field, "Foo::bar"), 1, "field receiver")
                .expect("a declared field type resolves `self.field.method()`");

            let undeclared = "pub struct Foo;\nimpl Foo {\n    pub fn bar(&self) {}\n}\npub struct Holder {\n    inner: u8,\n}\nimpl Holder {\n    fn go(&self) {\n        self.inner.bar();\n    }\n}\n";
            is(sites(undeclared, "Foo::bar"), 0, "field of another type")
                .expect("the same expression on a field of another type is not a call on ours");
        }
    }
}

mod running {
    use super::is;
    use crate::structure::Tests;
    use crate::run::{render, run, Verdict};

    fn passes() -> Result<(), String> {
        Ok(())
    }

    fn fails() -> Result<(), String> {
        Err("the claim came out false".to_string())
    }

    fn panics() -> Result<(), String> {
        panic!("the claim blew up")
    }

    fn refused(build: impl FnOnce() + std::panic::UnwindSafe) -> String {
        match std::panic::catch_unwind(build) {
            Ok(()) => "the tests took it".to_string(),
            Err(payload) => match payload.downcast_ref::<String>() {
                Some(message) => message.clone(),
                None => "refused without saying why".to_string(),
            },
        }
    }

    fn pair(tests: &mut Tests) -> (crate::structure::GrowthId, crate::structure::GrowthId) {
        let seed = tests.root("root");
        (tests.grow(seed, "a", passes, fails), tests.grow(seed, "b", passes, fails))
    }

    #[test]
    fn a_seed_is_worth_something_the_moment_it_is_rooted() {
        let mut rooted = Tests::new();
        let seed = rooted.root("crate::surface::Surface::scan");
        is(rooted.nodes[seed.0].label.as_str(), "crate::surface::Surface::scan", "seed label")
            .expect("the seed carries the path it roots on, which is what the emitted proof names");
        is(run(&rooted).credit, 1.0, "a seed on its own")
            .expect("a seed that exists is worth 1 before anything grows on it");

        let empty = Tests::new();
        is(run(&empty).credit, 0.0, "nothing rooted")
            .expect("an empty structure is worth nothing, so the 1 belongs to the seed");
    }

    #[test]
    fn a_growth_passes_only_when_its_breaking_case_fails() {
        let mut honest = Tests::new();
        let seed = honest.root("root");
        let claim = honest.grow(seed, "claim", passes, fails);
        is(run(&honest).verdict(claim).cloned(), Some(Verdict::Passed), "breaking case goes red")
            .expect("a claim that passes beside a neighbour that fails is a claim about something");

        let mut lying = Tests::new();
        let seed = lying.root("root");
        let claim = lying.grow(seed, "claim", passes, passes);
        is(
            run(&lying).verdict(claim).cloned(),
            Some(Verdict::Rejected(
                "the breaking case for claim passed, so there is nothing claim could get wrong"
                    .to_string(),
            )),
            "breaking case stays green",
        )
        .expect("the very same claim is rejected once nothing can turn it false");
    }

    mod from_a_growth_passes_only_when_its_breaking_case_fails {
        use super::*;

        #[test]
        fn a_claim_that_comes_out_false_fails_and_carries_why() {
            let mut broken = Tests::new();
            let seed = broken.root("root");
            let claim = broken.grow(seed, "claim", fails, fails);
            is(
                run(&broken).verdict(claim).cloned(),
                Some(Verdict::Failed("the claim came out false".to_string())),
                "claim came out false",
            )
            .expect("a failed claim reports the reason it gave, not a bare failure");

            let mut whole = Tests::new();
            let seed = whole.root("root");
            let claim = whole.grow(seed, "claim", passes, fails);
            is(run(&whole).verdict(claim).cloned(), Some(Verdict::Passed), "claim passes")
                .expect("swapping in a claim that passes is the only difference, so the reason is the claim's");
        }

        #[test]
        fn a_claim_that_blows_up_fails_on_what_it_said_rather_than_taking_the_grove_with_it() {
            let mut exploding = Tests::new();
            let seed = exploding.root("root");
            let first = exploding.grow(seed, "first", panics, fails);
            let second = exploding.grow(seed, "second", passes, fails);
            let report = run(&exploding);
            is(
                report.verdict(first).cloned(),
                Some(Verdict::Failed("the claim blew up".to_string())),
                "panicking claim",
            )
            .expect("a panic is the claim coming out false, reported in the claim's own words");
            is(report.verdict(second).cloned(), Some(Verdict::Passed), "the growth after it")
                .expect("the tests keeps going, so one panic is one failure and not the end of the run");

            let mut quiet = Tests::new();
            let seed = quiet.root("root");
            let first = quiet.grow(seed, "first", passes, fails);
            is(run(&quiet).verdict(first).cloned(), Some(Verdict::Passed), "claim that does not panic")
                .expect("the same growth without the panic passes, so the panic is what failed it");
        }

        #[test]
        fn a_rejected_growth_stops_what_leans_on_it_and_leaves_its_neighbours_alone() {
            let mut unfalsifiable = Tests::new();
            let seed = unfalsifiable.root("root");
            let claims_nothing = unfalsifiable.grow(seed, "claims_nothing", passes, passes);
            let sound = unfalsifiable.grow(seed, "sound", passes, fails);
            let elsewhere = unfalsifiable.grow(seed, "elsewhere", passes, fails);
            unfalsifiable.join("joins", &[claims_nothing.into(), sound.into()], passes, &[fails, fails]);
            let report = run(&unfalsifiable);
            is(report.connectors[0].clone(), None, "connector over a rejected growth")
                .expect("a rejected growth proves nothing, so what leans on it is never put to the question");
            is(report.verdict(elsewhere).cloned(), Some(Verdict::Passed), "an unrelated growth")
                .expect("nothing leans on the rejection over here, so this growth is still run and still counts");

            let mut sound_grove = Tests::new();
            let seed = sound_grove.root("root");
            let first = sound_grove.grow(seed, "claims_nothing", passes, fails);
            let second = sound_grove.grow(seed, "sound", passes, fails);
            sound_grove.join("joins", &[first.into(), second.into()], passes, &[fails, fails]);
            is(
                run(&sound_grove).connectors[0].clone(),
                Some(Verdict::Passed),
                "connector over two sound growths",
            )
            .expect("give the first growth a breaking case that bites and the very same connector runs");
        }

    }

    #[test]
    fn a_connector_is_not_run_when_a_growth_it_leans_on_failed() {
        let mut leaning = Tests::new();
        let seed = leaning.root("root");
        let first = leaning.grow(seed, "first", fails, fails);
        let second = leaning.grow(seed, "second", passes, fails);
        leaning.join("joins", &[first.into(), second.into()], passes, &[fails, fails]);
        let report = run(&leaning);
        is(
            report.connectors[0].clone(),
            None,
            "connector over a failed growth",
        )
        .expect("a failed growth settles everything above it, so the connector is never run to say so again");

        let mut sound = Tests::new();
        let seed = sound.root("root");
        let first = sound.grow(seed, "first", passes, fails);
        let second = sound.grow(seed, "second", passes, fails);
        sound.join("joins", &[first.into(), second.into()], passes, &[fails, fails]);
        is(run(&sound).connectors[0].clone(), Some(Verdict::Passed), "connector over sound growths")
            .expect("repair the one growth and the same connector runs, so the silence was its doing");
    }

    mod from_a_connector_is_not_run_when_a_growth_it_leans_on_failed {
        use super::*;

        #[test]
        fn a_growth_on_a_branch_is_not_run_when_that_branch_failed() {
            let mut broken = Tests::new();
            let (a, b) = pair(&mut broken);
            let branch = broken.join("joins", &[a.into(), b.into()], fails, &[fails, fails]);
            let above = broken.grow(branch, "above", passes, fails);
            is(run(&broken).verdict(above).cloned(), None, "growth on a failed branch")
                .expect("a branch that failed proves nothing about the level above, so nothing up there is asked");

            let mut sound = Tests::new();
            let (a, b) = pair(&mut sound);
            let branch = sound.join("joins", &[a.into(), b.into()], passes, &[fails, fails]);
            let above = sound.grow(branch, "above", passes, fails);
            is(
                run(&sound).verdict(above).cloned(),
                Some(Verdict::Passed),
                "growth on a sound branch",
            )
            .expect("the identical growth runs once the branch under it holds up, so the branch is what silenced it");
        }

        #[test]
        fn a_join_is_refused_unless_every_item_it_joins_brings_its_own_breaking_case() {
            is(
                refused(|| {
                    let mut tests = Tests::new();
                    let (a, b) = pair(&mut tests);
                    tests.join("joins", &[a.into(), b.into()], passes, &[fails]);
                }),
                "joins joins 2 items and carries 1 breaking case; there must be one for each".to_string(),
                "one breaking case short",
            )
            .expect("claiming two items on one breaking case is coverage the connector did not earn");

            is(
                refused(|| {
                    let mut tests = Tests::new();
                    let (a, b) = pair(&mut tests);
                    tests.join("joins", &[a.into(), b.into()], passes, &[fails, fails]);
                }),
                "the tests took it".to_string(),
                "one breaking case each",
            )
            .expect("the identical connector is taken once the second item brings its own way to fail");
        }

        #[test]
        fn a_branch_sits_one_level_below_the_deepest_thing_it_joins() {
            let mut within = Tests::new();
            let (a, b) = pair(&mut within);
            let joined = within.join("joins", &[a.into(), b.into()], passes, &[fails, fails]);
            is(within.nodes[joined.0].level, 1, "a branch of two seeds")
                .expect("two seeds sit at the top, so the branch joining them is one level down");

            let mut across = Tests::new();
            let (a, b) = pair(&mut across);
            let branch = across.join("branch", &[a.into(), b.into()], passes, &[fails, fails]);
            let above = across.grow(branch, "above", passes, fails);
            let reaches = across.join("reaches", &[a.into(), above.into()], passes, &[fails, fails]);
            is(across.nodes[reaches.0].level, 2, "a branch of a seed and a seed on a branch")
                .expect("the seed on the branch sits a level down, so the branch reaching it sits one further, and can be grown on");
        }

        #[test]
        fn the_report_shows_what_ran_and_accounts_for_what_did_not() {
            let mut mixed = Tests::new();
            let seed = mixed.root("root");
            let first = mixed.grow(seed, "first", passes, fails);
            let second = mixed.grow(seed, "second", fails, fails);
            mixed.join("joins", &[first.into(), second.into()], passes, &[fails, fails]);
            is(
                render(&mixed, &run(&mixed), 0.0),
                concat!(
                "seed    first                                                passed\n",
                "seed    second                                               failed  the claim came out false\n",
                "\n",
                "result: failed. 1 passed; 1 failed; 0 rejected; 1 not run\n",
                )
                .to_string(),
                "a tests with a failed seed",
            )
            .expect("the failed seed settles the branch that joins it, so that branch never runs and is counted, not printed");

            let mut sound = Tests::new();
            let seed = sound.root("root");
            let first = sound.grow(seed, "first", passes, fails);
            let second = sound.grow(seed, "second", passes, fails);
            let branch = sound
                .join("joins", &[first.into(), second.into()], passes, &[fails, fails]);
            let above = sound.grow(branch, "above", passes, fails);
            let third = sound.grow(seed, "third", passes, fails);
            sound.join("reaches", &[third.into(), above.into()], passes, &[fails, fails]);
            is(
                render(&sound, &run(&sound), 272.0),
                concat!(
                "seed    first                                                passed\n",
                "seed    second                                               passed\n",
                "branch  joins                                                passed\n",
                "seed    above                                                passed\n",
                "seed    third                                                passed\n",
                "branch  reaches                                              passed\n",
                "\n",
                "result: ok. 6 passed; 0 failed; 0 rejected; 0 not run\n",
                "score: -272 | 69 | -203, 2 branches deep\n",
                )
                .to_string(),
                "a tests where everything runs",
            )
            .expect("each line says whether it is a seed or a branch, and a sound run earns its score line");
        }

        #[test]
        fn a_connector_needs_one_breaking_case_per_growth_and_each_must_fail() {
            let mut short = Tests::new();
            let seed = short.root("root");
            let first = short.grow(seed, "first", passes, fails);
            let second = short.grow(seed, "second", passes, fails);
            short.join("joins", &[first.into(), second.into()], passes, &[fails, passes]);
            is(
                run(&short).connectors[0].clone(),
                Some(Verdict::Rejected(
                    "the breaking case for second on joins passed, so there is nothing second on joins could get wrong"
                        .to_string(),
                )),
                "one breaking case stays green",
            )
            .expect("a connector claiming two growths must be able to fail for either of them");

            let mut whole = Tests::new();
            let seed = whole.root("root");
            let first = whole.grow(seed, "first", passes, fails);
            let second = whole.grow(seed, "second", passes, fails);
            whole.join("joins", &[first.into(), second.into()], passes, &[fails, fails]);
            is(run(&whole).connectors[0].clone(), Some(Verdict::Passed), "both breaking cases go red")
                .expect("give the second growth a breaking case that bites and the connector earns it");
        }

        #[test]
        fn a_growth_climbs_a_level_with_every_connector_it_sits_above() {
            let mut climbed = Tests::new();
            let seed = climbed.root("root");
            let a = climbed.grow(seed, "a", passes, fails);
            let b = climbed.grow(seed, "b", passes, fails);
            let c = climbed.grow(seed, "c", passes, fails);
            let d = climbed.grow(seed, "d", passes, fails);
            let left = climbed.join("left", &[a.into(), b.into()], passes, &[fails, fails]);
            let right = climbed.join("right", &[c.into(), d.into()], passes, &[fails, fails]);
            let on_left = climbed.grow(left, "on_left", passes, fails);
            let on_right = climbed.grow(right, "on_right", passes, fails);
            let deeper = climbed.join("deeper", &[on_left.into(), on_right.into()], passes, &[fails, fails]);
            climbed.grow(deeper, "high", passes, fails);
            is(run(&climbed).credit, 96.0, "a seed two branches down")
                .expect("one root, four seeds, two branches worth 20 each, two seeds on them, a branch of those worth 40, and a seed on it worth 3");

            let mut flat = Tests::new();
            let seed = flat.root("root");
            let a = flat.grow(seed, "a", passes, fails);
            let b = flat.grow(seed, "b", passes, fails);
            let c = flat.grow(seed, "c", passes, fails);
            let d = flat.grow(seed, "d", passes, fails);
            let left = flat.join("left", &[a.into(), b.into()], passes, &[fails, fails]);
            let right = flat.join("right", &[c.into(), d.into()], passes, &[fails, fails]);
            let on_left = flat.grow(left, "on_left", passes, fails);
            let on_right = flat.grow(right, "on_right", passes, fails);
            flat.join("deeper", &[on_left.into(), on_right.into()], passes, &[fails, fails]);
            flat.grow(left, "high", passes, fails);
            is(run(&flat).credit, 95.0, "the same growth left on a branch")
                .expect("hang that last seed back on a first-level branch and it is worth 2, so the extra point is the depth");
        }

        #[test]
        fn a_branch_scores_as_deep_as_the_deepest_thing_it_joins() {
            let across = |far: bool| {
                let mut tests = Tests::new();
                let seed = tests.root("root");
                let a = tests.grow(seed, "a", passes, fails);
                let b = tests.grow(seed, "b", passes, fails);
                let c = tests.grow(seed, "c", passes, fails);
                let branch = tests.join("branch", &[a.into(), b.into()], passes, &[fails, fails]);
                let above = tests.grow(branch, "above", passes, fails);
                let other = if far { above } else { b };
                tests.join("across", &[c.into(), other.into()], passes, &[fails, fails]);
                run(&tests).credit
            };
            is(across(true), 69.0, "a branch joining a seed and another a level down")
                .expect("29 for the root, three seeds, a branch and the seed on it, plus 40 for two items reaching level one");

            is(across(false), 49.0, "the same branch joining two seeds instead")
                .expect("joining two things at the top earns 20, so the other 20 was the depth reached");
        }

        #[test]
        fn a_seed_runs_only_when_the_test_it_builds_on_passed() {
            let mut sour = Tests::new();
            let seed = sour.root("root");
            let under = sour.grow(seed, "under", fails, fails);
            let above = sour.grow(under, "above", passes, fails);
            is(run(&sour).verdict(above).cloned(), None, "a seed on a seed that failed")
                .expect("a seed on a test builds on it, so that test failing leaves the seed unasked");

            let mut sound = Tests::new();
            let seed = sound.root("root");
            let under = sound.grow(seed, "under", passes, fails);
            let above = sound.grow(under, "above", passes, fails);
            is(run(&sound).verdict(above).cloned(), Some(Verdict::Passed), "the same seed on one that passed")
                .expect("let the seed under it pass and the one above runs");
        }

        #[test]
        fn credit_counts_only_what_actually_passed() {
            let mut green = Tests::new();
            let seed = green.root("root");
            let a = green.grow(seed, "a", passes, fails);
            let b = green.grow(seed, "b", passes, fails);
            green.join("joins", &[a.into(), b.into()], passes, &[fails, fails]);
            is(run(&green).credit, 25.0, "everything passes")
                .expect("the root is 1, two seeds are 2 each, and a branch over both is 20");

            let mut red = Tests::new();
            let seed = red.root("root");
            let a = red.grow(seed, "a", fails, fails);
            let b = red.grow(seed, "b", passes, fails);
            red.join("joins", &[a.into(), b.into()], passes, &[fails, fails]);
            is(run(&red).credit, 3.0, "one seed breaks")
                .expect("the failed seed earns nothing and the branch over it never runs, so only the root and the sound seed count");
        }

        #[test]
        fn joining_a_seed_leans_on_every_growth_on_it() {
            let mut one_sour = Tests::new();
            let left = one_sour.root("left");
            let right = one_sour.root("right");
            one_sour.grow(left, "sound", passes, fails);
            one_sour.grow(left, "sour", fails, fails);
            one_sour.grow(right, "beside", passes, fails);
            one_sour.join("across", &[left.into(), right.into()], passes, &[fails, fails]);
            is(run(&one_sour).connectors[0].clone(), None, "a join of two seeds, one growth on them failed")
                .expect("naming a seed leans on everything grown on it, so one failed growth there stops the join");

            let mut all_sound = Tests::new();
            let left = all_sound.root("left");
            let right = all_sound.root("right");
            all_sound.grow(left, "sound", passes, fails);
            all_sound.grow(left, "mended", passes, fails);
            all_sound.grow(right, "beside", passes, fails);
            all_sound.join("across", &[left.into(), right.into()], passes, &[fails, fails]);
            is(run(&all_sound).connectors[0].clone(), Some(Verdict::Passed), "the same join with that growth mended")
                .expect("mend the one growth and the same join runs, so the failure was what stopped it");
        }

        #[test]
        fn joining_a_branch_leans_on_the_join_that_made_it() {
            let mut failed_below = Tests::new();
            let (a, b) = pair(&mut failed_below);
            let (c, d) = pair(&mut failed_below);
            let low = failed_below.join("low", &[a.into(), b.into()], fails, &[fails, fails]);
            let high = failed_below.join("high", &[c.into(), d.into()], passes, &[fails, fails]);
            failed_below.join("across", &[low.into(), high.into()], passes, &[fails, fails]);
            is(run(&failed_below).connectors[2].clone(), None, "a join of two branches, one of which failed")
                .expect("a branch named in a join stands on the join that made it, so that join failing stops this one");

            let mut sound_below = Tests::new();
            let (a, b) = pair(&mut sound_below);
            let (c, d) = pair(&mut sound_below);
            let low = sound_below.join("low", &[a.into(), b.into()], passes, &[fails, fails]);
            let high = sound_below.join("high", &[c.into(), d.into()], passes, &[fails, fails]);
            sound_below.join("across", &[low.into(), high.into()], passes, &[fails, fails]);
            is(run(&sound_below).connectors[2].clone(), Some(Verdict::Passed), "the same join over two sound branches")
                .expect("let the lower join pass and the same join above it runs");
        }
    }
}

mod staging {
    use super::is;
    use crate::paths::{cache_dir, project_root, stage_dir};
    use std::path::{Path, PathBuf};

    fn tree(tag: &str, dirs: &[(&str, Option<&str>)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("sapling-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (dir, manifest) in dirs {
            let at = if dir.is_empty() { root.clone() } else { root.join(dir) };
            std::fs::create_dir_all(&at).expect("the temp directory is ours to make");
            if let Some(text) = manifest {
                std::fs::write(at.join("Cargo.toml"), text)
                    .expect("the temp manifest is ours to write");
            }
        }
        root
    }

    fn at(root: &Path, inner: &str) -> String {
        if inner.is_empty() {
            return root.display().to_string();
        }
        root.join(inner).display().to_string()
    }

    fn rooted(start: PathBuf) -> Result<String, String> {
        project_root(&start).map(|p| p.display().to_string())
    }

    #[test]
    fn the_project_root_is_the_workspace_when_there_is_one_and_the_crate_when_there_is_not() {
        let shared = tree(
            "workspace",
            &[
                ("", Some("[workspace]\nmembers = [\"member\"]\n")),
                ("member", Some("[package]\nname = \"member\"\n")),
                ("member/src", None),
            ],
        );
        is(rooted(shared.join("member/src")), Ok(at(&shared, "")), "a member of a workspace")
            .expect("one project gets one stage, so a member answers with the workspace that owns it");

        let alone = tree(
            "alone",
            &[("crate", Some("[package]\nname = \"alone\"\n")), ("crate/src", None)],
        );
        is(rooted(alone.join("crate/src")), Ok(at(&alone, "crate")), "a crate in no workspace")
            .expect("take the workspace away and the very same crate becomes its own root");
    }

    mod from_the_project_root_is_the_workspace_when_there_is_one_and_the_crate_when_there_is_not {
        use super::*;

        #[test]
        fn a_directory_under_no_manifest_at_all_is_refused() {
            let bare = tree("bare", &[("nothing", None)]);
            let nowhere = bare.join("nothing");
            is(
                rooted(nowhere.clone()),
                Err(format!("{} sits under no Cargo.toml", nowhere.display())),
                "no manifest anywhere above",
            )
            .expect("sapling stages beside a manifest, so without one there is nowhere to put anything");

            let manifested = tree("manifested", &[("something", Some("[package]\nname = \"x\"\n"))]);
            is(
                rooted(manifested.join("something")),
                Ok(at(&manifested, "something")),
                "a manifest right there",
            )
            .expect("put a manifest in that directory and it answers, so the manifest is what was missing");
        }

        #[test]
        fn the_stage_sits_beside_the_manifest_while_the_cache_rides_with_the_build_output() {
            let project = tree("split", &[("", Some("[package]\nname = \"split\"\n")), ("src", None)],);
            let inside = project.join("src");

            is(
                stage_dir(&inside).map(|p| p.display().to_string()),
                Ok(at(&project, ".sapling")),
                "the stage",
            )
            .expect("staged notes live with the project, where a cargo clean will never reach them");

            let previous = std::env::var("CARGO_TARGET_DIR").ok();
            unsafe { std::env::set_var("CARGO_TARGET_DIR", "/somewhere/else") };
            let directed = cache_dir(&inside).map(|p| p.display().to_string());
            unsafe { std::env::remove_var("CARGO_TARGET_DIR") };
            let defaulted = cache_dir(&inside).map(|p| p.display().to_string());
            if let Some(dir) = previous {
                unsafe { std::env::set_var("CARGO_TARGET_DIR", dir) };
            }

            is(directed, Ok("/somewhere/else/.sapling".to_string()), "a directed target dir")
                .expect("the cache follows wherever cargo was told to build, so a clean there takes it too");
            is(defaulted, Ok(at(&project, "target/.sapling")), "the default target dir")
                .expect("with nothing directing it the cache lands under the project's own target, so the variable is what moved it");
        }
    }
}

mod sessions {
    use super::is;
    use crate::session::{block, splice};

    #[test]
    fn an_edited_note_gives_back_the_code_it_was_carrying() {
        let note = "fn a() {}\n\n/= test\n";
        is(block(note), Some("fn a() {}".to_string()), "a note with a test on it")
            .expect("everything above the line that evaluates it is the test, and that is what gets written back");

        let bare = "fn a() {}\n";
        is(block(bare), None, "the same code with nothing evaluating it")
            .expect("the eval line is what marks where the test ends, so a note without one holds nothing to write back");
    }

    mod from_an_edited_note_gives_back_the_code_it_was_carrying {
        use super::*;

        #[test]
        fn the_edit_lands_where_the_original_stood_and_leaves_the_rest_alone() {
            let source = "fn before() {}\n\nfn claim() { old }\n\nfn after() {}\n";
            is(
                splice(source, "fn claim() { old }", "fn claim() { new }"),
                Ok("fn before() {}\n\nfn claim() { new }\n\nfn after() {}\n".to_string()),
                "one occurrence",
            )
            .expect("only the claim moves, so its neighbours are untouched by the write-back");

            is(
                splice(source, "fn missing() {}", "fn other() {}"),
                Err("the source moved under the session; re-run to pick it up".to_string()),
                "text that is not there",
            )
            .expect("a file that changed underneath is not one to write blindly into");
        }

        #[test]
        fn text_that_appears_twice_is_refused_rather_than_guessed_at() {
            let twice = "fn a() {}\n\nfn a() {}\n";
            is(
                splice(twice, "fn a() {}", "fn b() {}"),
                Err("that text appears twice in the file, so there is no telling which to replace"
                    .to_string()),
                "two identical spans",
            )
            .expect("with two candidates there is no right answer, so it declines instead of picking");

            let once = "fn a() {}\n\nfn c() {}\n";
            is(
                splice(once, "fn a() {}", "fn b() {}"),
                Ok("fn b() {}\n\nfn c() {}\n".to_string()),
                "one span",
            )
            .expect("make it unambiguous and the very same edit goes through");
        }
    }
}

mod marking {
    use super::is;
    use crate::extract::{find, Mark};
    use crate::SourceFile;

    fn scan(src: &str) -> Vec<crate::extract::Found> {
        find(&[SourceFile { module: "one.rs".to_string(), text: src.to_string(), publishable: true }])
            .expect("the source parses")
    }

    fn marks(src: &str) -> Vec<(String, Mark)> {
        scan(src).into_iter().map(|f| (f.name, f.mark)).collect()
    }

    #[test]
    fn only_a_marked_function_is_a_test() {
        is(
            marks("#[sapling::seed(widen)]\nfn a() {}\n"),
            vec![("a".to_string(), Mark::Roots(vec!["widen".to_string()]))],
            "a marked function",
        )
        .expect("the marker is what makes a function a test, and it carries the seed it roots on");

        is(marks("fn a() {}\n"), vec![], "the same function unmarked")
            .expect("without the marker it is ordinary code, so nothing is collected");
    }

    mod from_only_a_marked_function_is_a_test {
        use super::*;

        #[test]
        fn a_seed_may_be_named_by_the_path_to_its_function() {
            is(
                marks("#[sapling::seed(track::TrackData::total_samples)]\nfn a() {}\n"),
                vec![("a".to_string(), Mark::Roots(vec!["track::TrackData::total_samples".to_string()]))],
                "a marker naming a path",
            )
            .expect("a path names the function as well as a label does, so it is carried whole");

            is(
                find(&[SourceFile {
                    module: "one.rs".to_string(),
                    text: "#[sapling::seed(\"total_samples\")]\nfn a() {}\n".to_string(),
                    publishable: true,
                }])
                .map(|found| found.len()),
                Err("`#[sapling::seed]` takes names, comma separated: expected identifier".to_string()),
                "a marker naming a quoted string",
            )
            .expect("a string is not a name, so the same seed quoted is refused");
        }

        #[test]
        fn a_breaking_case_names_the_claim_it_breaks_rather_than_a_seed() {
            is(
                marks("#[sapling::breaks(a_claim)]\nfn counter() {}\n"),
                vec![("counter".to_string(), Mark::Breaks("a_claim".to_string()))],
                "a breaking case",
            )
            .expect("a breaking case points at its claim, which is what pairs the two");

            is(
                marks("#[sapling::seed(a_claim)]\nfn counter() {}\n"),
                vec![("counter".to_string(), Mark::Roots(vec!["a_claim".to_string()]))],
                "the same name under the other marker",
            )
            .expect("the identical argument means a seed under `seed`, so the marker is what decides");
        }

        #[test]
        fn a_marked_function_inside_a_module_is_still_found() {
            is(
                marks("mod inner {\n    #[sapling::seed(widen)]\n    fn a() {}\n}\n")
                    .into_iter()
                    .map(|(n, _)| n)
                    .collect::<Vec<_>>(),
                vec!["a".to_string()],
                "nested in a module",
            )
            .expect("tests live where the code they test lives, which is rarely the crate root");

            is(
                marks("mod inner {\n    fn a() {}\n}\n").into_iter().map(|(n, _)| n).collect::<Vec<_>>(),
                Vec::<String>::new(),
                "nested and unmarked",
            )
            .expect("nesting does not mark anything by itself, so the marker is still what counts");
        }

        #[test]
        fn a_marker_from_another_crate_is_not_ours_to_claim() {
            is(
                marks("#[other::seed(widen)]\nfn t() {}\n"),
                vec![],
                "someone else's `seed` attribute",
            )
            .expect("a two-part attribute path is not enough; the first part has to be sapling's own");

            is(
                marks("#[sapling::seed(widen)]\nfn t() {}\n"),
                vec![("t".to_string(), Mark::Roots(vec!["widen".to_string()]))],
                "sapling's own",
            )
            .expect("swap the crate back and the identical attribute is collected, so the prefix is what decides");
        }

        #[test]
        fn several_seeds_on_one_marker_are_all_carried() {
            is(
                marks("#[sapling::seed(a, b)]\nfn t() {}\n"),
                vec![("t".to_string(), Mark::Roots(vec!["a".to_string(), "b".to_string()]))],
                "two seeds",
            )
            .expect("an argument list is how a test names more than one target, so both survive");

            is(
                marks("#[sapling::seed(a)]\nfn t() {}\n"),
                vec![("t".to_string(), Mark::Roots(vec!["a".to_string()]))],
                "one seed",
            )
            .expect("naming one carries one, so the list length is the test's and not a default");
        }
    }
}

mod staging_a_copy {
    use super::is;
    use crate::sandbox::{module_of, raise};
    use std::path::Path;

    #[test]
    fn a_file_under_src_answers_with_the_module_path_it_will_have() {
        let root = Path::new("/p");
        is(module_of(root, "/p/src/width.rs"), Some("width".to_string()), "a plain module")
            .expect("the harness calls a test by path, so the path has to come from where it sits");
        is(module_of(root, "/p/src/a/b.rs"), Some("a::b".to_string()), "a nested module")
            .expect("nesting on disk is nesting in the path");

        is(module_of(root, "/elsewhere/src/width.rs"), None, "a file outside this project")
            .expect("a file the project does not own has no module path here, and says so");
    }

    mod from_a_file_under_src_answers_with_the_module_path_it_will_have {
        use super::*;

        #[test]
        fn a_crate_root_names_no_module_of_its_own() {
            let root = Path::new("/p");
            is(module_of(root, "/p/src/lib.rs"), Some(String::new()), "lib.rs")
                .expect("the crate root is reached by the crate name alone, with nothing after it");
            is(module_of(root, "/p/src/a/mod.rs"), Some("a".to_string()), "mod.rs")
                .expect("a mod.rs is its directory, not a module named mod");
        }

        #[test]
        fn raising_reaches_a_private_function_and_leaves_a_public_one_alone() {
            let (text, lifted) = raise("fn hidden() {}\n", &["hidden".to_string()]);
            is(text, "pub fn hidden() {}\n".to_string(), "a private function")
                .expect("the harness is another crate, so a private test has to be reachable in the copy");
            is(lifted, vec!["hidden".to_string()], "what was raised")
                .expect("every transform on the copy is recorded, so it can be told from the real source");

            let (same, none) = raise("pub fn shown() {}\n", &["shown".to_string()]);
            is(same, "pub fn shown() {}\n".to_string(), "an already public function")
                .expect("what is already reachable is left exactly as written");
            is(none, Vec::<String>::new(), "nothing to raise")
                .expect("nothing was changed, so nothing is claimed to have been");
        }
    }
}

mod keeping_out_of_git {
    use super::is;
    use crate::ignore::{listed, with_sapling, worth_asking, ASKED};
    use std::path::PathBuf;

    fn plot(tag: &str, git: bool, gitignore: Option<&str>, asked: bool) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("sapling-git-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let stage = root.join(".sapling");
        std::fs::create_dir_all(&stage).expect("the temp plot is ours to make");
        if git {
            std::fs::create_dir_all(root.join(".git")).expect("a .git marker");
        }
        if let Some(text) = gitignore {
            std::fs::write(root.join(".gitignore"), text).expect("a .gitignore");
        }
        if asked {
            std::fs::write(stage.join(ASKED), "").expect("the asked marker");
        }
        (stage, root)
    }

    #[test]
    fn it_asks_once_in_a_repo_that_does_not_already_ignore_the_stage() {
        let (stage, root) = plot("fresh", true, None, false);
        is(worth_asking(&stage, &root), true, "a fresh repo")
            .expect("a project under git that says nothing about the stage is the one case to ask about");

        let (stage, root) = plot("again", true, None, true);
        is(worth_asking(&stage, &root), false, "the same repo once asked")
            .expect("asked once is asked; changing your mind afterwards is yours to do, not ours to chase");
    }

    mod from_it_asks_once_in_a_repo_that_does_not_already_ignore_the_stage {
        use super::*;

        #[test]
        fn there_is_nothing_to_ask_outside_git_or_where_it_is_already_ignored() {
            let (stage, root) = plot("nogit", false, None, false);
            is(worth_asking(&stage, &root), false, "no repo at all")
                .expect("with nothing tracking the directory there is nothing to keep out of");

            let (stage, root) = plot("already", true, Some("target\n.sapling/\n"), false);
            is(worth_asking(&stage, &root), false, "already ignored")
                .expect("a project that already says so has answered the question");

            let (stage, root) = plot("other", true, Some("target\n"), false);
            is(worth_asking(&stage, &root), true, "ignoring something else")
                .expect("a .gitignore that never mentions the stage has not answered it");
        }

        #[test]
        fn the_entry_is_added_without_disturbing_what_was_there() {
            is(
                with_sapling("target\n"),
                "target\n.sapling/\n".to_string(),
                "a file ending in a newline",
            )
            .expect("what someone already ignores stays exactly as they wrote it");

            is(
                with_sapling("target"),
                "target\n.sapling/\n".to_string(),
                "a file with no trailing newline",
            )
            .expect("a missing newline would otherwise glue the entry onto their last line");

            is(with_sapling(""), ".sapling/\n".to_string(), "an empty file")
                .expect("an empty file gains the entry and nothing else, with no leading blank line");
        }

        #[test]
        fn only_the_stage_counts_as_the_stage_being_listed() {
            is(listed(".sapling\n"), true, "without the slash")
                .expect("both spellings ignore the directory, so both are an answer");
            is(listed("  .sapling/  \n"), true, "surrounded by spaces")
                .expect("what git reads is the trimmed line");

            is(listed(".saplingish/\n"), false, "a different name that starts the same")
                .expect("a longer name is another directory entirely, and answers nothing");
        }
    }
}

mod taking_the_marker {
    use super::is;
    use crate::manifest::{marker_crate, marker_source, names_marker, take_marker};

    fn somewhere() -> (String, toml_edit::Value) {
        ("path".to_string(), toml_edit::Value::from("/some/where"))
    }

    #[test]
    fn a_crate_is_given_the_marker_only_when_it_does_not_have_it() {
        let bare = "[package]\nname = \"m\"\n";
        is(names_marker(bare), false, "a manifest that never names it")
            .expect("a crate without the marker cannot compile the attributes, so it has to be told");

        let given = take_marker(bare, somewhere()).expect("the manifest parses");
        is(names_marker(&given), true, "the same manifest once given it")
            .expect("adding it is what makes the attributes resolve, so it has to show up afterwards");
    }

    mod from_a_crate_is_given_the_marker_only_when_it_does_not_have_it {
        use super::*;

        #[test]
        fn the_marker_is_found_wherever_a_manifest_lists_dependencies() {
            is(
                names_marker("[dev-dependencies]\nsapling = \"0.1\"\n"),
                true,
                "listed under dev-dependencies",
            )
            .expect("a project may want tests only in development, and that still counts as having it");

            is(
                names_marker("[dependencies]\nsaplingish = \"0.1\"\n"),
                false,
                "a different crate whose name starts the same",
            )
            .expect("another crate is another crate, however close the spelling");
        }

        #[test]
        fn what_was_already_in_the_manifest_survives_being_given_the_marker() {
            let had = "[package]\nname = \"m\"\n\n[dependencies]\nserde = \"1\"\n";
            let given = take_marker(had, somewhere()).expect("the manifest parses");
            is(given.contains("serde = \"1\""), true, "a dependency that was already there")
                .expect("nothing a person wrote is worth losing to a setup step");
            is(given.contains("/some/where"), true, "where the marker is reached")
                .expect("without somewhere to reach it the entry names a crate nobody can find");
        }

        #[test]
        fn a_project_is_pointed_at_wherever_this_binary_came_from() {
            let (how, _) = marker_source();
            is(["git", "path"].contains(&how.as_str()), true, "how a project reaches it")
                .expect("a manifest entry has to say where a crate comes from, and those are the two ways");

            is(
                how == "git",
                option_env!("CARGO_PKG_REPOSITORY").is_some_and(|u| !u.trim().is_empty()),
                "git exactly when sapling itself names a repository",
            )
            .expect("installed from a repository it points others there; built from a clone it can only point at the clone");
        }

        #[test]
        fn the_marker_crate_sits_beside_the_binary_that_was_built() {
            let at = marker_crate();
            is(at.join("Cargo.toml").exists(), true, "the marker crate's manifest")
                .expect("init writes this path into someone's project, so it has to be a real crate");
            is(
                crate::sandbox::package_name(&at).as_deref(),
                Ok("sapling"),
                "what that crate is called",
            )
            .expect("the attributes are spelled `sapling::`, so the crate it points at has to be sapling");
        }
    }
}

mod where_a_seed_lives {
    use super::is;
    use crate::stage::within;
    use crate::surface::{Item, Visibility};
    use std::path::PathBuf;

    fn crate_at(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("sapling-within-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("the temp crate is ours to make");
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"viz\"\n")
            .expect("its manifest");
        root
    }

    fn item(module: &str, owner: Option<&str>, name: &str) -> Item {
        Item {
            name: name.to_string(),
            owner: owner.map(str::to_string),
            module: module.to_string(),
            owner_module: None,
            visibility: Visibility::File,
            params: 1,
            type_params: 0,
            takes_mut: false,
            is_unsafe: false,
            fallible: false,
            signature: crate::surface::Signature::default(),
            room_after: 0,
        }
    }

    #[test]
    fn a_seed_answers_to_its_path_inside_its_own_crate_not_the_one_you_typed() {
        let root = crate_at("nested");
        let source = root.join("src/state.rs").display().to_string();
        is(
            within(&item(&source, None, "compander_ratio")),
            Ok("state::compander_ratio".to_string()),
            "a function in a module",
        )
        .expect("the harness names it from inside its crate, so the crate's own name must not be in it");

        let root = crate_at("rooted");
        let source = root.join("src/lib.rs").display().to_string();
        is(within(&item(&source, None, "widen")), Ok("widen".to_string()), "a function at the crate root")
            .expect("at the root there is no module to go through, so nothing is put in front of it");
    }

    mod from_a_seed_answers_to_its_path_inside_its_own_crate_not_the_one_you_typed {
        use super::*;

        #[test]
        fn a_method_carries_the_type_that_owns_it() {
            let root = crate_at("owned");
            let source = root.join("src/dynamics.rs").display().to_string();
            is(
                within(&item(&source, Some("RunningNorm"), "deviation")),
                Ok("dynamics::RunningNorm::deviation".to_string()),
                "a method on a type",
            )
            .expect("a method is reached through its type, so leaving the type out names nothing");

            is(
                within(&item(&source, None, "deviation")),
                Ok("dynamics::deviation".to_string()),
                "a free function of the same name",
            )
            .expect("the same name without an owner is a different item, so the owner is what separates them");
        }
    }
}

mod uncovering {
    use super::is;
    use crate::sandbox::{raise, GATE};

    fn staged(text: &str, names: &[&str]) -> String {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        raise(text, &names).0
    }

    #[test]
    fn the_gate_that_hides_a_test_is_lifted_only_in_the_copy() {
        let source = format!("{GATE}\n#[sapling::seed(w)]\nfn claim() -> u8 {{ 1 }}\n");
        is(staged(&source, &["claim"]).contains(GATE), false, "above a test we know")
            .expect("the gate is what keeps a test out of an ordinary build, so the copy has to lift it");

        is(staged(&source, &["claim"]).contains("#[sapling::seed(w)]"), true, "the marker itself")
            .expect("the marker is what the harness reads, so lifting the gate must not take it too");
    }

    mod from_the_gate_that_hides_a_test_is_lifted_only_in_the_copy {
        use super::*;

        #[test]
        fn a_gate_of_someone_elses_is_left_exactly_where_it_was() {
            let theirs = format!("{GATE}\nfn their_own_dead_code() -> u8 {{ 1 }}\n");
            is(staged(&theirs, &["claim"]).contains(GATE), true, "a gate above something else")
                .expect("a project may gate its own code this way, and that is none of sapling's business");

            let ours = format!("{GATE}\nfn claim() -> u8 {{ 1 }}\n");
            is(staged(&ours, &["claim"]).contains(GATE), false, "a gate above one of ours")
                .expect("what decides is whether a test this run knows about stands under it");
        }

        #[test]
        fn nothing_else_in_the_file_moves() {
            let source = format!(
                "use std::fmt;\n\npub fn widen(n: i32) -> i32 {{ n * 2 }}\n\n{GATE}\nfn claim() -> u8 {{ 1 }}\n"
            );
            let out = staged(&source, &["claim"]);
            is(out.contains("use std::fmt;"), true, "an import above it")
                .expect("the copy is the project's own code, so only the lines sapling names may change");
            is(out.contains("pub fn widen(n: i32) -> i32 { n * 2 }"), true, "the function under test")
                .expect("the thing being tested has to arrive in the copy exactly as written");
            is(out.ends_with('\n'), true, "the trailing newline")
                .expect("a file that ended in a newline still does, so nothing downstream sees a change");
        }
    }
}

mod pairing {
    use super::is;
    use crate::extract::{Found, Mark};
    use crate::sandbox::pair;

    fn claim(name: &str, seed: &str) -> Found {
        Found {
            name: name.to_string(),
            mark: Mark::Roots(vec![seed.to_string()]),
            source: "one.rs".to_string(),
            line: 1,
            text: String::new(),
        }
    }

    fn breaking(name: &str, claimed: &str) -> Found {
        Found {
            name: name.to_string(),
            mark: Mark::Breaks(claimed.to_string()),
            source: "one.rs".to_string(),
            line: 9,
            text: String::new(),
        }
    }

    fn paired_names(found: &[Found], known: &[String]) -> Result<Vec<String>, String> {
        pair(found, known).map(|ps| ps.iter().map(|p| p.claim.name.clone()).collect())
    }

    #[test]
    fn a_claim_and_the_case_that_breaks_it_pair_up() {
        let sound = vec![claim("flattens", "widen"), breaking("is_not_neutral", "flattens")];
        is(
            paired_names(&sound, &["widen".to_string()]),
            Ok(vec!["flattens".to_string()]),
            "a claim standing beside its breaking case",
        )
        .expect("the pair is the unit sapling runs, so a claim and its breaking case become one entry");

        let alone = vec![claim("flattens", "widen")];
        is(
            paired_names(&alone, &["widen".to_string()]).is_err(),
            true,
            "the same claim with its breaking case taken away",
        )
        .expect("a claim with nothing to come out the other way proves nothing, so it is refused");
    }

    mod from_a_claim_and_the_case_that_breaks_it_pair_up {
        use super::*;

        #[test]
        fn a_breaking_case_whose_claim_is_absent_is_refused_by_name_and_line() {
            let orphan = vec![
                claim("flattens", "widen"),
                breaking("is_not_neutral", "flattens"),
                breaking("is_also_one", "a_claim_that_was_removed"),
            ];
            let refused = pair(&orphan, &["widen".to_string()])
                .map(|_| ())
                .expect_err("a breaking case naming no claim is refused");
            is(refused.contains("is_also_one"), true, "the offending breaking case named")
                .expect("the refusal points at the breaking case, so it can be found without a search");
            is(refused.contains("one.rs:9"), true, "its source and line")
                .expect("naming the line is what makes the refusal actionable rather than a complaint");

            let claimed = vec![
                claim("flattens", "widen"),
                breaking("is_not_neutral", "flattens"),
                claim("is_also_one_claim", "widen"),
                breaking("is_also_one", "is_also_one_claim"),
            ];
            is(
                paired_names(&claimed, &["widen".to_string()]).map(|mut n| {
                    n.sort();
                    n
                }),
                Ok(vec!["flattens".to_string(), "is_also_one_claim".to_string()]),
                "the same breaking case once its claim is present",
            )
            .expect("restoring the claim it names is the only change, so the absent claim is what was refused");
        }
    }
}

mod codes {
    use super::is;
    use crate::codes::{refused, Code, ALL};

    #[test]
    fn a_code_resolves_from_the_name_it_prints() {
        is(
            Code::named(Code::BreakingCase.name()),
            Ok(Code::BreakingCase),
            "the name a refusal prints",
        )
        .expect("the name in the message is the handle someone types back, so it has to resolve");

        is(Code::named("E::Nope").is_err(), true, "a name no code answers to")
            .expect("an unknown code is refused rather than guessed at, so a typo says so");
    }

    mod from_a_code_resolves_from_the_name_it_prints {
        use super::*;

        fn command_in(said: &str) -> String {
            said.split("sapling help -e ")
                .nth(1)
                .and_then(|rest| rest.split_whitespace().next())
                .expect("a refusal prints the command that explains it")
                .to_string()
        }

        #[test]
        fn the_command_a_refusal_prints_resolves_back_to_its_own_code() {
            for code in ALL {
                let said = refused(*code, "A breaking case is required.", &["    x  one.rs:1".to_string()]);
                is(Code::named(&command_in(&said)), Ok(*code), "the command as it was printed")
                    .expect("someone copies that command out of the message, so it must resolve exactly as printed");
            }

            let quoted = format!("sapling help -e `{}` for more info.", Code::BreakingCase.name());
            is(Code::named(&command_in(&quoted)).is_err(), true, "the same command with the code in backticks")
                .expect("backticks would travel with the copied text and resolve to nothing, which is why the command prints it bare");
        }
    }
}

mod noting {
    use super::is;
    use crate::hook::SaplingHook;
    use crate::session::{Entry, Walked};
    use acord_core::interp::Interpreter;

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
        let note = entries[0].note();
        let mut interp = Interpreter::new();
        SaplingHook::install(&mut interp, entries.iter().map(walked).collect())
            .expect("a fresh interpreter has no sapling hook yet");
        let doc = acord_core::eval::evaluate_document_with_interp(&mut interp, &note);
        Doc {
            results: doc.results.iter().map(|r| r.result.clone()).collect(),
            errors: doc.errors.iter().map(|e| e.error.clone()).collect(),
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

        let carried = crate::session::block(&entry("widens", "passed", "").note());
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
    use crate::hook::SaplingHook;
    use crate::session::{Walked, TREES};
    use acord_core::interp::{Interpreter, Lead, Role, Tree, TreeNode};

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

    fn evaluated(plot: Vec<Walked>, page: &str) -> (Result<String, String>, Vec<String>) {
        opened(plot, Vec::new(), page)
    }

    fn opened(plot: Vec<Walked>, open: Vec<String>, page: &str) -> (Result<String, String>, Vec<String>) {
        let mut interp = Interpreter::new();
        SaplingHook::over(&mut interp, Vec::new(), plot, open, Tree::default())
            .expect("a fresh interpreter has no sapling hook yet");
        let doc = acord_core::eval::evaluate_document_with_interp(&mut interp, &format!("{page}\n"));
        (
            doc.results
                .first()
                .map(|r| r.result.clone())
                .ok_or_else(|| format!("`{page}` put nothing on the page")),
            doc.errors.iter().map(|e| e.error.clone()).collect(),
        )
    }

    fn drawn(plot: Vec<Walked>) -> (Result<Tree, String>, Vec<String>) {
        let (result, raised) = evaluated(plot, TREES);
        let tree = result.and_then(|json| {
            serde_json::from_str::<Tree>(&json).map_err(|e| format!("{e} in {json}"))
        });
        (tree, raised)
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
            .on_click(acord_core::interp::Act::new("centre", vec![claim.clone()]))
            .on_double(acord_core::interp::Act::new("single", vec![claim]))
    }

    #[test]
    fn the_plot_draws_every_test_as_a_node_of_the_diagram() {
        let (drawn_as, raised) = drawn(vec![
            grown("widen", "widening_three_gives_six", "passed"),
            grown("widen", "widening_none_gives_none", "failed"),
            grown("narrow", "narrowing_six_gives_three", "passed"),
        ]);

        is(raised, Vec::<String>::new(), "what drawing the plot raised")
            .expect("the plot page carries only this line, so anything raised is the page failing rather than a test");
        is(
            drawn_as,
            Ok(tips(vec![
                growth("narrowing_six_gives_three", Role::Good, "passed"),
                growth("widening_none_gives_none", Role::Bad, "failed"),
                growth("widening_three_gives_six", Role::Good, "passed"),
            ])),
            "the diagram the renderer is handed",
        )
        .expect("every test is a node saying how it came out, and tests joined by nothing are all tips");

        let (flat, _) = drawn(Vec::new());
        is(flat, Ok(tips(Vec::new())), "a plot with nothing planted")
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
                let (result, _) = opened(plot.clone(), open, TREES);
                let tree: Tree = serde_json::from_str(&result.expect("the plot draws")).expect("the plot is a tree");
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
            let (result, _) = drawn(ran.clone());
            let tree = result.expect("the plot draws");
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
            let (drawn_as, _) = drawn(vec![
                grown("widen", "widening_three_gives_six", "passed"),
                grown("narrow", "narrowing_six_gives_three", "passed"),
                grown("widen + narrow", "they_undo_each_other", "passed"),
                grown("they_undo_each_other", "undoing_twice_is_undoing_once", "passed"),
            ]);
            is(
                joins(&drawn_as.expect("the plot draws")),
                vec![
                    ("narrowing_six_gives_three".to_string(), "they_undo_each_other".to_string()),
                    ("they_undo_each_other".to_string(), "undoing_twice_is_undoing_once".to_string()),
                    ("widening_three_gives_six".to_string(), "they_undo_each_other".to_string()),
                ],
                "a join across two seeds with a test grown on it",
            )
            .expect("each test on a joined seed leads into the join, and the join leads into what grew on it");

            let (leaf_only, _) = drawn(vec![
                grown("widen", "widening_three_gives_six", "passed"),
                grown("widen", "they_undo_each_other", "passed"),
            ]);
            is(joins(&leaf_only.expect("the plot draws")), vec![], "the same test rooted on one seed")
                .expect("rooting it on one seed makes it a tip beside the other, so the joined names are what link");
        }

        #[test]
        fn a_growth_that_did_not_pass_carries_its_reason_under_its_name() {
            let (drawn_as, _) = drawn(vec![reasoned(
                "widen",
                "widening_is_doubling",
                "rejected",
                "the breaking case passed",
            )]);
            is(
                drawn_as,
                Ok(tips(vec![growth("widening_is_doubling\nthe breaking case passed", Role::Warning, "rejected")])),
                "a rejected growth",
            )
            .expect("a breaking case that passed is a warning, and the reason it gave is the line under its name");

            let (drawn_as, _) = drawn(vec![grown("widen", "widening_is_doubling", "not run")]);
            is(
                drawn_as,
                Ok(tips(vec![growth("widening_is_doubling", Role::Muted, "not run")])),
                "a growth that never ran",
            )
            .expect("with no reason given there is no second line, and a growth that never ran is muted");
        }

        #[test]
        fn the_plot_read_inline_is_the_nested_value_it_always_was() {
            let plot = || vec![grown("widen", "widening_three_gives_six", "passed")];
            is(
                evaluated(plot(), "/= structure").0,
                Ok(r#"{widen: {widening_three_gives_six: "passed"}}"#.to_string()),
                "the plot inline",
            )
            .expect("only the tree is described; the other formats still read the plot as seeds holding verdicts");

            is(
                evaluated(plot(), TREES).0,
                Ok(r#"{"nodes":[{"label":"widening_three_gives_six","role":"Good","badge":"passed","on_click":{"name":"centre","args":["widening_three_gives_six"]},"on_double":{"name":"single","args":["widening_three_gives_six"]}}],"lead":"Tips"}"#.to_string()),
                "the same plot as a tree",
            )
            .expect("the tree format takes the host's description rather than shaping the nested value");
        }
    }
}

mod preparing {
    use super::is;
    use crate::prepare::{declared, run, DECLARED};

    fn plot(named: &str, said: Option<&str>) -> std::path::PathBuf {
        let at = std::env::temp_dir().join(format!("sapling-prepare-{named}"));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(at.join(".sapling")).expect("a plot to stand in");
        if let Some(said) = said {
            std::fs::write(at.join(".sapling").join(DECLARED), said).expect("the declaration writes");
        }
        at
    }

    fn holds(at: &std::path::Path, key: &str) -> Option<bool> {
        let said = declared(&at.join(".sapling"))?;
        run(at, &said).ok().map(|carried| carried.holds(key))
    }

    #[test]
    fn what_the_plot_leaves_set_is_what_the_build_is_given() {
        let told = plot("set", Some("export SAPLING_PROVISIONED=a-static-prefix"));
        is(holds(&told, "SAPLING_PROVISIONED"), Some(true), "a variable the plot exported")
            .expect("a prepare exists to leave an environment behind, so what it set is what the build must be handed");

        let silent = plot("unset", Some("true"));
        is(holds(&silent, "SAPLING_PROVISIONED"), Some(false), "the same variable with nothing exporting it")
            .expect("a prepare that sets nothing hands nothing across, so the setting is what put it there");
    }

    mod from_what_the_plot_leaves_set_is_what_the_build_is_given {
        use super::*;

        #[test]
        fn a_plot_that_declares_nothing_is_not_prepared_at_all() {
            let bare = plot("bare", None);
            is(declared(&bare.join(".sapling")), None, "a plot with no declaration")
                .expect("preparing is opt-in, so a plot that says nothing gets the environment sapling already had");

            let empty = plot("empty", Some("   \n"));
            is(declared(&empty.join(".sapling")), None, "a declaration holding only blank space")
                .expect("an empty file is a plot saying nothing, not a plot asking for an empty command");
        }

        #[test]
        fn a_prepare_that_fails_says_what_went_wrong_rather_than_building_anyway() {
            let broken = plot("broken", Some("echo 'no such prefix' >&2; false"));
            let why = run(&broken, &declared(&broken.join(".sapling")).expect("it declares one"))
                .map(|_| ())
                .expect_err("a prepare that exits non-zero is refused");
            is(why.contains("no such prefix"), true, "what the failing command said")
                .expect("the project's own words are what explain it, so they are carried rather than replaced");

            let fine = plot("fine", Some("echo 'ready'"));
            is(
                run(&fine, &declared(&fine.join(".sapling")).expect("it declares one")).is_ok(),
                true,
                "the same shape of command when it succeeds",
            )
            .expect("exiting well is what decides it, so a command that talks and succeeds is not refused for talking");
        }

        #[test]
        fn what_was_carried_never_prints_itself() {
            let told = plot("quiet", Some("export SAPLING_SECRET=do-not-print-me"));
            let carried = run(&told, &declared(&told.join(".sapling")).expect("it declares one"))
                .expect("the prepare succeeds");
            let shown = format!("{carried:?}");
            is(shown.contains("do-not-print-me"), false, "a captured value under debug formatting")
                .expect("a prepared environment holds whatever the machine holds, so printing one would spill every secret on it");
            is(shown.contains("settings"), true, "what it prints instead")
                .expect("it still says how much it carried, because a count is what a report needs and a value is not");
        }
    }
}

mod building {
    use super::is;
    use crate::building::{declared, landed, BY_DEFAULT, DECLARED};

    fn stage(said: Option<&str>) -> std::path::PathBuf {
        let at = std::env::temp_dir().join(format!("sapling-build-{}", said.unwrap_or("none").len()));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).expect("a stage to stand in");
        if let Some(said) = said {
            std::fs::write(at.join(DECLARED), said).expect("the declaration writes");
        }
        at
    }

    fn artifact(name: &str, at: &str) -> String {
        format!(
            r#"{{"reason":"compiler-artifact","target":{{"name":"{name}"}},"executable":"{at}"}}"#
        )
    }

    #[test]
    fn where_the_build_says_it_put_the_harness_is_where_it_is_looked_for() {
        let out = format!(
            "{}\n{}\n",
            artifact("some-dependency", "/elsewhere/dep"),
            artifact("sapling-harness", "/staged/target/debug/sapling-harness")
        );
        is(
            landed(&out, "sapling-harness").map(|p| p.display().to_string()),
            Some("/staged/target/debug/sapling-harness".to_string()),
            "the path the build reported",
        )
        .expect("the layout inside a target directory is cargo's to decide, so the path is read from what it said rather than built by hand");

        let quiet = format!("{}\n", artifact("some-dependency", "/elsewhere/dep"));
        is(landed(&quiet, "sapling-harness"), None, "a build that never mentions the harness")
            .expect("naming the harness is what finds it, so a build that did not produce one reports nothing rather than a guess");
    }

    mod from_where_the_build_says_it_put_the_harness_is_where_it_is_looked_for {
        use super::*;

        #[test]
        fn a_library_artifact_is_not_mistaken_for_something_to_run() {
            let lib = r#"{"reason":"compiler-artifact","target":{"name":"sapling-harness"},"executable":null}"#;
            is(landed(lib, "sapling-harness"), None, "the harness built as a library")
                .expect("only an artifact carrying an executable can be run, so one without is passed over");

            let bin = artifact("sapling-harness", "/staged/target/debug/sapling-harness");
            is(
                landed(&bin, "sapling-harness").is_some(),
                true,
                "the same target once it carries one",
            )
            .expect("the executable field is what decides it, so the very same target with one is found");
        }

        #[test]
        fn a_plot_that_says_nothing_is_built_the_ordinary_way() {
            is(declared(&stage(None)), BY_DEFAULT.to_string(), "a stage with no declaration")
                .expect("most projects build with plain cargo, so saying nothing gets that rather than an error");

            is(
                declared(&stage(Some("cargo +nightly build --features wide"))),
                "cargo +nightly build --features wide".to_string(),
                "a stage that names its own",
            )
            .expect("a project that builds differently says so, and what it says is used instead of the ordinary way");
        }
    }
}

mod placing {
    use super::is;
    use crate::sandbox::Placed;
    use std::collections::BTreeSet;

    fn plot() -> Placed<'static> {
        Placed {
            nodes: BTreeSet::from(["widen", "widens_and_narrows"]),
            growths: BTreeSet::from(["widens_three", "narrows_three"]),
            unplaced: BTreeSet::from(["stuck"]),
        }
    }

    fn named(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn a_test_may_name_functions_branches_and_tests_alike() {
        is(
            plot().nowhere(&named(&["widen", "widens_and_narrows", "widens_three"])),
            Vec::<String>::new(),
            "a branch naming a function, a branch and a test",
        )
        .expect("each of the three is somewhere in the tree, so the branch knows what it means");

        is(plot().nowhere(&named(&["widen", "nowhere"])), vec!["nowhere".to_string()], "a branch naming a function and a name that is nowhere")
            .expect("the function is fine and the missing name is the only one out of place");
    }

    #[test]
    fn a_test_naming_one_test_is_a_seed_on_it() {
        is(plot().nowhere(&named(&["widens_three"])), Vec::<String>::new(), "a test naming one other test")
            .expect("one test is somewhere to grow, so a test naming it is a seed on it and nothing is out of place");

        is(plot().nowhere(&named(&["widening_three"])), vec!["widening_three".to_string()], "a test naming a misspelt test")
            .expect("a name that matches no test is out of place, so the seed above is placed on what it named");
    }

    #[test]
    fn a_test_waiting_on_a_stuck_one_is_not_blamed_for_it() {
        is(plot().nowhere(&named(&["stuck", "widens_three"])), Vec::<String>::new(), "a branch naming a test that could not be placed")
            .expect("the stuck test carries its own fault, so the one waiting on it has none of its own");

        is(plot().nowhere(&named(&["gone", "widens_three"])), vec!["gone".to_string()], "a branch naming a name that was never a test")
            .expect("a name that is nowhere is this test's own fault, not something it waits on");
    }
}

mod answering_to {
    use super::is;
    use crate::stage::{aliases, Planted};

    fn seed(label: &str, path: &str) -> Planted {
        Planted {
            label: label.to_string(),
            path: path.to_string(),
            within: path.to_string(),
            source: "one.rs".to_string(),
        }
    }

    #[test]
    fn a_seed_answers_to_its_path_as_well_as_its_label() {
        let planted = [seed("deviation", "dynamics::RunningNorm::deviation")];
        is(
            aliases(&planted).get("dynamics::RunningNorm::deviation").cloned(),
            Some("deviation".to_string()),
            "a seed named by the path it was planted on",
        )
        .expect("the path names the same function as the label, so it reaches the same seed");

        let shared = [seed("near", "shared::path"), seed("far", "shared::path")];
        is(
            aliases(&shared).get("shared::path").cloned(),
            None,
            "a path two seeds were planted on",
        )
        .expect("a name two seeds answer to means neither, so it reaches no seed");
    }
}

mod seeding_from_the_map {
    use super::{is, scan};
    use crate::seeding::{call_of, function_map, placed, Scanned};
    use crate::session::{Entry, Session};
    use crate::SourceFile;

    const TWO_ITEMS: &str = "fn free(x: i32) -> i32 { x }\n\nimpl Palette {\n    fn shade(&self, by: f32) -> f32 { by }\n    fn new(hue: f32) -> Palette { Palette }\n}\n\nfn after() {}\n";

    fn landed(name: &str) -> String {
        let surface = scan(TWO_ITEMS, true);
        let item = surface.items.iter().find(|i| i.name == name).expect("the function is in the source");
        placed(TWO_ITEMS, item.room_after, "PAIR").0
    }

    #[test]
    fn a_pair_lands_after_the_item_that_holds_its_function() {
        is(
            landed("free"),
            "fn free(x: i32) -> i32 { x }\n\nPAIR\n\nimpl Palette {\n    fn shade(&self, by: f32) -> f32 { by }\n    fn new(hue: f32) -> Palette { Palette }\n}\n\nfn after() {}\n".to_string(),
            "a pair for a free function",
        )
        .expect("the pair sits straight after the function it tests");

        is(
            landed("shade"),
            "fn free(x: i32) -> i32 { x }\n\nimpl Palette {\n    fn shade(&self, by: f32) -> f32 { by }\n    fn new(hue: f32) -> Palette { Palette }\n}\n\nPAIR\n\nfn after() {}\n".to_string(),
            "a pair for a method",
        )
        .expect("a method's pair goes after the whole impl, since inside it the test would be a method too");
    }

    mod from_a_pair_lands_after_the_item_that_holds_its_function {
        use super::*;

        #[test]
        fn the_wrapper_calls_a_method_through_its_type_with_a_slot_for_its_receiver() {
            let surface = scan(TWO_ITEMS, true);
            let called = |name: &str| call_of(surface.items.iter().find(|i| i.name == name).expect("in the source"));
            is(
                called("shade"),
                "Palette::shade(todo!(\"the Palette\"), todo!(\"by: f32\"))".to_string(),
                "a method taking &self",
            )
            .expect("a method is called through its type, with the receiver as the first slot to fill");

            is(
                called("new"),
                "Palette::new(todo!(\"hue: f32\"))".to_string(),
                "an associated function with no receiver",
            )
            .expect("with no receiver there is no receiver slot, only the arguments");
        }
    }

    fn mapped(test_marker: &str) -> (Vec<String>, Vec<Vec<usize>>) {
        let text = format!("fn a() {{ b() }}\n\nfn b() {{}}\n\n{test_marker}\nfn t() -> Result<(), String> {{ a(); Ok(()) }}\n");
        let files = vec![SourceFile { module: "m.rs".to_string(), text, publishable: true }];
        let scanned = Scanned {
            surface: crate::Surface::scan(&files).expect("the grammar parses it"),
            found: crate::extract::find(&files).expect("the markers parse"),
            planted: Vec::new(),
        };
        let map = function_map(&scanned, &[]);
        (map.nodes.iter().map(|n| n.label.clone()).collect(), map.nodes.iter().map(|n| n.links.clone()).collect())
    }

    #[test]
    fn the_map_links_a_caller_to_what_it_calls_and_leaves_out_the_tests() {
        is(
            mapped("#[sapling::seed(a)]"),
            (vec!["m::a".to_string(), "m::b".to_string()], vec![vec![1], vec![]]),
            "a program of two functions and a test marked on the first",
        )
        .expect("the two functions are cards, the call from a to b is a link, and the test is not a function of the program");

        is(
            mapped("#[inline]"),
            (vec!["m::a".to_string(), "m::b".to_string(), "m::t".to_string()], vec![vec![1], vec![], vec![0]]),
            "the same source with the test left unmarked",
        )
        .expect("an unmarked function is part of the program, so it is a card with its call to a");
    }

    #[test]
    fn an_appended_test_reads_back_last_and_not_run() {
        let dir = std::env::temp_dir().join(format!("sapling-append-{}", std::process::id()));
        let entry = |claim: &str, verdict: &str| Entry {
            seed: "widen".to_string(),
            claim: claim.to_string(),
            breaks: format!("{claim}_breaks"),
            source: "src/lib.rs".to_string(),
            line: 1,
            verdict: verdict.to_string(),
            reason: String::new(),
            text: format!("fn {claim}() {{}}"),
        };
        Session { entries: vec![entry("first", "passed")] }.write(&dir).expect("a session writes");
        let landing = Session::append(&dir, &entry("second", "not run")).expect("an entry appends");
        let read = Session::read(&dir).expect("the session reads back");
        is(
            (
                landing.file_name().and_then(|n| n.to_str()).map(str::to_string),
                read.iter().map(|w| (w.claim.clone(), w.verdict.clone())).collect::<Vec<_>>(),
                std::fs::read_to_string(dir.join("as-found").join("002-second.md")).ok(),
            ),
            (
                Some("002-second.md".to_string()),
                vec![
                    ("the plot".to_string(), "plot".to_string()),
                    ("first".to_string(), "passed".to_string()),
                    ("second".to_string(), "not run".to_string()),
                ],
                Some("fn second() {}\n\n/= test\n".to_string()),
            ),
            "one test appended to a session of one",
        )
        .expect("it takes the next number, reads back last as not run, and keeps an as-found copy to write back against");

        let missing = std::env::temp_dir().join(format!("sapling-append-none-{}", std::process::id()));
        is(
            Session::append(&missing, &entry("third", "not run")),
            Err(format!("{}: No such file or directory (os error 2)", missing.join("index.tsv").display())),
            "a directory holding no session",
        )
            .expect("there is no index to add to, so nothing is written as if there were");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

mod connecting_a_branch {
    use super::is;
    use crate::connecting::check;
    use crate::sandbox::pair;
    use crate::stage::resolve;
    use crate::Surface;

    const PROGRAM: &str = "pub fn shade(x: f32) -> f32 { x * 2.0 }\n\
pub fn tint(x: f32) -> f32 { x + 1.0 }\n\
pub fn paint(x: f32) -> f32 { tint(shade(x)) }\n\
pub fn run() -> f32 { paint(1.0) }\n\
\n\
#[sapling::seed(shade)]\n\
fn shade_doubles() -> Result<(), String> { if shade(1.0) == 2.0 { Ok(()) } else { Err(String::new()) } }\n\
\n\
#[sapling::breaks(shade_doubles)]\n\
fn shade_is_not_one() -> Result<(), String> { if shade(1.0) == 1.0 { Ok(()) } else { Err(String::new()) } }\n\
\n\
#[sapling::seed(tint)]\n\
fn tint_adds_one() -> Result<(), String> { if tint(1.0) == 2.0 { Ok(()) } else { Err(String::new()) } }\n\
\n\
#[sapling::breaks(tint_adds_one)]\n\
fn tint_is_not_still() -> Result<(), String> { if tint(1.0) == 1.0 { Ok(()) } else { Err(String::new()) } }\n\
\n\
#[sapling::seed(shade)]\n\
fn shade_keeps_zero() -> Result<(), String> { if shade(0.0) == 0.0 { Ok(()) } else { Err(String::new()) } }\n\
\n\
#[sapling::breaks(shade_keeps_zero)]\n\
fn shade_moves_one() -> Result<(), String> { if shade(1.0) == 1.0 { Ok(()) } else { Err(String::new()) } }\n";

    fn judged(tag: &str, joined: &str, claim: &str, breaks: [&str; 2]) -> Result<(), String> {
        let root = std::env::temp_dir().join(format!("sapling-connect-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).expect("a temp crate");
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"paint\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")
            .expect("its manifest");
        let branch = format!(
            "\n#[sapling::seed({joined})]\nfn painted() -> Result<(), String> {{ {claim}; Ok(()) }}\n\
             \n#[sapling::breaks(painted)]\nfn painted_breaks_shade() -> Result<(), String> {{ {}; Ok(()) }}\n\
             \n#[sapling::breaks(painted)]\nfn painted_breaks_tint() -> Result<(), String> {{ {}; Ok(()) }}\n",
            breaks[0], breaks[1]
        );
        std::fs::write(root.join("src/lib.rs"), format!("{PROGRAM}{branch}")).expect("its source");
        let files = crate::read_rust_files(&[root.display().to_string().as_str()]).expect("the crate reads");
        let surface = Surface::scan(&files).expect("the grammar parses it");
        let found = crate::extract::find(&files).expect("the markers parse");
        let planted = vec![resolve(&surface, "shade").expect("shade is here"), resolve(&surface, "tint").expect("tint is here")];
        let paired = pair(&found, &["shade".to_string(), "tint".to_string()]).expect("every claim pairs");
        let judged = check(&surface, &found, &planted, &paired);
        let _ = std::fs::remove_dir_all(&root);
        judged
    }

    fn refusal(lines: &[&str]) -> Result<(), String> {
        Err(format!(
            "A branch has to go through the function where the things it joins meet. These do not: [Code#`E::Unconnected_Branch`] - See: sapling help -e E::Unconnected_Branch for more info.\n\n{}",
            lines.join("\n")
        ))
    }

    #[test]
    fn a_branch_is_taken_only_when_it_goes_through_where_its_roots_meet() {
        is(
            judged("through", "shade_doubles, tint_adds_one", "paint(1.0)", ["paint(0.0)", "paint(2.0)"]),
            Ok(()),
            "a branch whose claim and breaking cases all call paint",
        )
        .expect("paint calls both shade and tint, so a branch going through it connects what it joins");

        is(
            judged("around", "shade_doubles, tint_adds_one", "shade(1.0) + tint(1.0)", ["shade(0.0)", "tint(0.0)"]),
            refusal(&[
                "    painted joins shade_doubles (lib::shade) and tint_adds_one (lib::tint)",
                "        painted calls none of the functions where they meet",
                "        painted_breaks_shade calls none of the functions where they meet",
                "        painted_breaks_tint calls none of the functions where they meet",
                "        they meet in lib::paint",
            ]),
            "the same branch calling shade and tint side by side",
        )
        .expect("calling both roots is not connecting them; the branch has to go through paint, where they meet");
    }

    mod from_a_branch_is_taken_only_when_it_goes_through_where_its_roots_meet {
        use super::*;

        #[test]
        fn a_breaking_case_that_misses_the_meeting_is_refused_by_name() {
            is(
                judged("one-break", "shade_doubles, tint_adds_one", "paint(1.0)", ["paint(0.0)", "tint(0.0)"]),
                refusal(&[
                    "    painted joins shade_doubles (lib::shade) and tint_adds_one (lib::tint)",
                    "        painted_breaks_tint calls none of the functions where they meet",
                    "        they meet in lib::paint",
                ]),
                "a branch whose second breaking case calls tint alone",
            )
            .expect("each breaking case has to show the meeting point coming out false, so the one that skips it is named");
        }

        #[test]
        fn joining_two_tests_of_one_function_is_refused() {
            is(
                judged("same-root", "shade_doubles, shade_keeps_zero", "paint(1.0)", ["paint(0.0)", "paint(2.0)"]),
                refusal(&[
                    "    painted joins shade_doubles (lib::shade) and shade_keeps_zero (lib::shade)",
                    "        everything it joins roots in `lib::shade`; a branch joins different functions",
                ]),
                "a branch joining two tests that both root in shade",
            )
            .expect("both items root in shade, so there is nothing between them to connect");
        }
    }
}
