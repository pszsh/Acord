use std::rc::Rc;

use crate::interp::tree::shape;
use crate::interp::{
    DisplayFormat, ExternHandle, Interpreter, InterpreterHook, Lead, Role, Tree, TreeNode, Value,
};

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted {
        return Ok(());
    }
    Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
}

fn shaped(given: &str, src: &str) -> Result<Vec<TreeNode>, String> {
    let mut interp = Interpreter::new();
    if !given.is_empty() {
        interp.exec(given).map_err(|e| e.to_string())?;
    }
    let v = interp.eval(src).map_err(|e| e.to_string())?;
    Ok(shape(&v).nodes)
}

fn number(label: &str) -> TreeNode {
    TreeNode::new(label).role(Role::Number)
}

mod shape_a_value {
    use super::*;

    #[test]
    fn a_list_is_the_tree_and_takes_no_row_of_its_own() {
        is(shaped("", "[1, 2]"), Ok(vec![number("1"), number("2")]), "a list of two")
            .expect("the outer list is the tree itself, so its items are the top rows");

        is(
            shaped("", "[[1, 2]]"),
            Ok(vec![TreeNode::new("[array]")
                .role(Role::Muted)
                .with_children(vec![number("1"), number("2")])]),
            "a list inside the list",
        )
        .expect("only the outer list goes without a row; a list inside it is a node holding its items");
    }

    mod from_a_list_is_the_tree_and_takes_no_row_of_its_own {
        use super::*;

        #[test]
        fn a_field_is_a_child_named_by_its_key() {
            is(
                shaped("", "{a: 1}"),
                Ok(vec![TreeNode::new("{object}")
                    .role(Role::Muted)
                    .with_children(vec![number("1").keyed("a")])]),
                "a struct with one field",
            )
            .expect("a field keeps the name its struct gave it, apart from the value it holds");

            is(
                shaped("", "[[1]]"),
                Ok(vec![TreeNode::new("[array]")
                    .role(Role::Muted)
                    .with_children(vec![number("1")])]),
                "a list with one item",
            )
            .expect("an item in a list has a place and no name, so it carries no key");
        }

        mod from_a_field_is_a_child_named_by_its_key {
            use super::*;

            #[test]
            fn a_declared_struct_is_headed_by_its_type_name() {
                is(
                    shaped("Struct Point { x, y }\nlet p: Point = {x: 1, y: 2}", "p"),
                    Ok(vec![TreeNode::new("Point")
                        .role(Role::Name)
                        .with_children(vec![number("1").keyed("x"), number("2").keyed("y")])]),
                    "a Point",
                )
                .expect("a declared struct is named by its type, and the type tag is not a field");

                is(
                    shaped("", "{x: 1, y: 2}"),
                    Ok(vec![TreeNode::new("{object}")
                        .role(Role::Muted)
                        .with_children(vec![number("1").keyed("x"), number("2").keyed("y")])]),
                    "the same fields undeclared",
                )
                .expect("without a declaration there is no name to show, so the heading is the muted placeholder");
            }
        }

        #[test]
        fn a_number_reads_as_the_number_it_is() {
            is(shaped("", "[2, 2.5]"), Ok(vec![number("2"), number("2.5")]), "two numbers")
                .expect("a whole number reads without a trailing .0, and every number is in the number role");

            is(shaped("", "[\"2\"]"), Ok(vec![TreeNode::new("\"2\"")]), "text that looks like a number")
                .expect("text keeps its quotes and stays plain, so the role is what tells it from a number");
        }

        #[test]
        fn nothing_reads_as_a_muted_null() {
            is(
                shape(&Value::Array(vec![Value::Void])).nodes,
                vec![TreeNode::new("null").role(Role::Muted)],
                "a list holding nothing",
            )
            .expect("an empty value has no text of its own, so it is named and muted");

            is(
                shape(&Value::Array(vec![Value::Str(String::new())])).nodes,
                vec![TreeNode::new("\"\"")],
                "a list holding empty text",
            )
            .expect("empty text is still text, and reads as the two quotes around it");
        }
    }
}

mod render_through_hooks {
    use super::*;

    struct Described {
        name: &'static str,
        priority: i32,
    }

    impl InterpreterHook for Described {
        fn name(&self) -> &str {
            self.name
        }

        fn priority(&self) -> i32 {
            self.priority
        }

        fn build_tree(&self, h: &ExternHandle) -> Option<Tree> {
            (h.kind == "Deck").then(|| Tree {
                nodes: vec![TreeNode::new("described").role(Role::Good)],
                lead: Lead::Tips,
            })
        }
    }

    struct Displayed {
        priority: i32,
    }

    impl InterpreterHook for Displayed {
        fn name(&self) -> &str {
            "displayed"
        }

        fn priority(&self) -> i32 {
            self.priority
        }

        fn display_extern(&self, h: &ExternHandle, fmt: DisplayFormat) -> Option<Value> {
            (h.kind == "Deck" && fmt == DisplayFormat::Tree)
                .then(|| Value::Array(vec![Value::Str("pin".into())]))
        }
    }

    fn handle(kind: &str) -> Value {
        Value::Extern(ExternHandle { kind: kind.into(), id: 1 })
    }

    fn with(hooks: Vec<Rc<dyn InterpreterHook>>) -> Interpreter {
        let mut interp = Interpreter::new();
        for hook in hooks {
            interp.register_hook(hook).expect("each test hook has its own name");
        }
        interp
    }

    fn described_tree() -> Tree {
        Tree { nodes: vec![TreeNode::new("described").role(Role::Good)], lead: Lead::Tips }
    }

    #[test]
    fn a_host_describes_the_tree_for_its_own_objects() {
        let interp = with(vec![Rc::new(Described { name: "described", priority: 0 })]);

        is(interp.render_tree(&handle("Deck")), described_tree(), "a Deck")
            .expect("the host's description is the tree, lead and roles included");

        is(
            interp.render_tree(&handle("Card")),
            Tree { nodes: vec![TreeNode::new("<Card #1>")], lead: Lead::Root },
            "a Card the host does not describe",
        )
        .expect("a kind the host leaves alone is shaped by default, as the handle it is");
    }

    mod from_a_host_describes_the_tree_for_its_own_objects {
        use super::*;
        use crate::interp::Act;

        struct Acting {
            declared: &'static [&'static str],
        }

        impl InterpreterHook for Acting {
            fn name(&self) -> &str {
                "acting"
            }

            fn acts(&self) -> &[&str] {
                self.declared
            }

            fn build_tree(&self, h: &ExternHandle) -> Option<Tree> {
                (h.kind == "Deck").then(|| Tree {
                    nodes: vec![TreeNode::new("card")
                        .on_click(Act::new("open", vec!["3".into()]))
                        .on_double(Act::new("launch", vec![]))],
                    lead: Lead::Root,
                })
            }
        }

        fn refused(declared: &'static [&'static str]) -> (Option<bool>, Option<bool>) {
            let tree = with(vec![Rc::new(Acting { declared })]).render_tree(&handle("Deck"));
            let node = &tree.nodes[0];
            (
                node.on_click.as_ref().map(|a| a.undeclared),
                node.on_double.as_ref().map(|a| a.undeclared),
            )
        }

        #[test]
        fn an_act_the_host_did_not_declare_is_refused() {
            is(refused(&["open"]), (Some(false), Some(true)), "a host declaring open and attaching launch too")
                .expect("launch was never declared, so it arrives refused while open arrives as given");

            is(refused(&["open", "launch"]), (Some(false), Some(false)), "the same host declaring both")
                .expect("declare launch as well and neither act is refused");
        }

        mod from_an_act_the_host_did_not_declare_is_refused {
            use super::*;

            struct Offering {
                declared: &'static [&'static str],
            }

            impl InterpreterHook for Offering {
                fn name(&self) -> &str {
                    "offering"
                }

                fn acts(&self) -> &[&str] {
                    self.declared
                }

                fn build_tree(&self, h: &ExternHandle) -> Option<Tree> {
                    (h.kind == "Deck").then(|| Tree {
                        nodes: vec![TreeNode::new("card").action("Deal", Act::new("deal", vec!["3".into()]))],
                        lead: Lead::Root,
                    })
                }
            }

            fn offered(declared: &'static [&'static str]) -> Vec<bool> {
                let tree = with(vec![Rc::new(Offering { declared })]).render_tree(&handle("Deck"));
                tree.nodes[0].actions.iter().map(|a| a.act.undeclared).collect()
            }

            #[test]
            fn a_button_on_a_card_is_refused_like_a_click() {
                is(offered(&["open"]), vec![true], "a host offering a deal button it never declared")
                    .expect("the button's act is held to the same declaration as a click");

                is(offered(&["deal"]), vec![false], "the same host declaring deal")
                    .expect("declare the act and the button arrives as given");
            }
        }

        #[test]
        fn the_first_host_in_order_to_answer_shapes_the_object() {
            let displayed_first = with(vec![
                Rc::new(Displayed { priority: 5 }),
                Rc::new(Described { name: "described", priority: 0 }),
            ]);
            is(
                displayed_first.render_tree(&handle("Deck")),
                Tree { nodes: vec![TreeNode::new("\"pin\"")], lead: Lead::Root },
                "a host that only displays, ranked above one that describes",
            )
            .expect("the higher host answered first, so its display is shaped and the description is never asked");

            let described_first = with(vec![
                Rc::new(Displayed { priority: 0 }),
                Rc::new(Described { name: "described", priority: 5 }),
            ]);
            is(described_first.render_tree(&handle("Deck")), described_tree(), "the same two, ranked the other way")
                .expect("with the describing host first, its description wins over the other's display");
        }
    }
}

mod carry_a_tree_as_text {
    use super::*;

    #[test]
    fn a_node_writes_only_what_differs_from_plain() {
        let plain = Tree { nodes: vec![TreeNode::new("x")], lead: Lead::Root };
        is(
            serde_json::to_string(&plain).expect("a tree always serialises"),
            r#"{"nodes":[{"label":"x"}]}"#.to_string(),
            "a plain node",
        )
        .expect("a node with nothing to say beyond its label writes only its label");

        let said = Tree {
            nodes: vec![TreeNode::new("x").role(Role::Good).badge("passed").marked()],
            lead: Lead::Tips,
        };
        is(
            serde_json::to_string(&said).expect("a tree always serialises"),
            r#"{"nodes":[{"label":"x","role":"Good","badge":"passed","marked":true}],"lead":"Tips"}"#
                .to_string(),
            "a node with a role, a badge and a mark, led from the tips",
        )
        .expect("each thing a host says is written, and only those");
    }

    mod from_a_node_writes_only_what_differs_from_plain {
        use super::*;
        use crate::interp::Act;

        #[test]
        fn an_act_is_written_with_its_arguments() {
            let acting = Tree {
                nodes: vec![TreeNode::new("x").on_click(Act::new("open", vec!["3".into()]))],
                lead: Lead::Root,
            };
            is(
                serde_json::to_string(&acting).expect("a tree always serialises"),
                r#"{"nodes":[{"label":"x","on_click":{"name":"open","args":["3"]}}]}"#.to_string(),
                "a node with a click act",
            )
            .expect("the act is its name and its arguments, and a declared act says nothing more");

            let mut refused = acting.clone();
            refused.refuse_undeclared(&[]);
            is(
                serde_json::to_string(&refused).expect("a tree always serialises"),
                r#"{"nodes":[{"label":"x","on_click":{"name":"open","args":["3"],"undeclared":true}}]}"#
                    .to_string(),
                "the same act refused",
            )
            .expect("a refused act carries that it was refused, so the viewport can say so");
        }

        #[test]
        fn what_was_left_out_reads_back_as_plain() {
            is(
                serde_json::from_str::<TreeNode>(r#"{"label":"x"}"#).map_err(|e| e.to_string()),
                Ok(TreeNode::new("x")),
                "a node written with its label alone",
            )
            .expect("everything omitted comes back as its plain default");

            is(
                serde_json::from_str::<TreeNode>(r#"{"label":"x","folded":true}"#).map_err(|e| e.to_string()),
                Ok(TreeNode::new("x").folded()),
                "a node written folded",
            )
            .expect("what was written is what comes back, so a folded node stays folded");
        }
    }
}

mod find_a_node {
    use super::*;

    fn sample() -> Tree {
        Tree {
            nodes: vec![TreeNode::new("a").with_children(vec![
                TreeNode::new("b"),
                TreeNode::new("c").with_children(vec![TreeNode::new("d")]),
            ])],
            lead: Lead::Root,
        }
    }

    #[test]
    fn a_path_names_one_node_from_the_top() {
        let mut tree = sample();
        is(tree.at_mut(&[0, 1, 0]).map(|n| n.label.clone()), Some("d".to_string()), "path 0.1.0")
            .expect("each step is a child index, starting from the top rows");

        is(tree.at_mut(&[0, 2]).map(|n| n.label.clone()), None, "path 0.2")
            .expect("a step past the last child names nothing");
    }

    #[test]
    fn a_node_counts_everything_under_it() {
        let tree = sample();
        is(tree.nodes[0].descendants(), 3, "under a").expect("children and their children all count");

        is(tree.nodes[0].children[0].descendants(), 0, "under b")
            .expect("a node with no children hides nothing");
    }
}

mod lay_out_a_diagram {
    use super::*;

    fn diagram(links: &[&[usize]]) -> Tree {
        Tree {
            nodes: links
                .iter()
                .enumerate()
                .map(|(i, to)| TreeNode::new(format!("n{i}")).linked_to(to.to_vec()))
                .collect(),
            lead: Lead::Tips,
        }
    }

    #[test]
    fn each_node_sits_one_tier_below_the_deepest_node_feeding_it() {
        let joined = diagram(&[&[3], &[3], &[], &[4], &[]]);
        is(joined.tiers(), vec![vec![0, 1, 2], vec![3], vec![4]], "three tests, a join of two of them, and a test grown on the join")
            .expect("the tests are the top tier, the join is under them, and what grew on it is under that");

        let unlinked = diagram(&[&[], &[], &[], &[], &[]]);
        is(unlinked.tiers(), vec![vec![0, 1, 2, 3, 4]], "the same five with no links")
            .expect("with nothing joining them every node is a tip, so there is one tier");
    }

    mod from_each_node_sits_one_tier_below_the_deepest_node_feeding_it {
        use super::*;

        #[test]
        fn a_join_sits_under_the_nodes_it_joins() {
            let crossed = diagram(&[&[5], &[5], &[4], &[4], &[], &[]]);
            is(crossed.tiers()[1].clone(), vec![5, 4], "a join of the right pair given before a join of the left pair")
                .expect("the join of the two on the left is drawn on the left, whatever order the joins were given in");

            let straight = diagram(&[&[4], &[4], &[5], &[5], &[], &[]]);
            is(straight.tiers()[1].clone(), vec![4, 5], "the same joins given in the order they sit")
                .expect("joins already given left to right stay that way");
        }

        #[test]
        fn a_tree_is_a_diagram_only_when_something_links() {
            is((diagram(&[&[1], &[]]).is_diagram(), diagram(&[&[], &[]]).is_diagram()), (true, false), "one link, then none")
                .expect("a single link makes the nodes a diagram, and a tree with none stays the outline it was");
        }
    }
}
