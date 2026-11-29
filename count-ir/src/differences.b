```rust
fn brute(bounds: &[(Node, Node, i64)], values: &FxHashMap<Node, i64>) -> bool {
    bounds.iter().all(|&(x, y, c)| values[&x] - values[&y] <= c)
}

fn assignments(nodes: &[Node], span: i64) -> Vec<FxHashMap<Node, i64>> {
    let mut all = vec![FxHashMap::from_iter([(Node::Zero, 0)])];
    for &node in nodes {
        all = all
            .into_iter()
            .flat_map(|known| {
                (-span..=span).map(move |v| {
                    let mut next = known.clone();
                    next.insert(node, v);
                    next
                })
            })
            .collect();
    }
    all
}

fn first_wrong_answer(bounds: &[(Node, Node, i64)], span: i64) -> Option<(Node, Node, i64)> {
    let nodes = [Node::Value(1), Node::Value(2), Node::Value(3)];
    let mut differences = Differences::default();
    for &node in &nodes {
        differences.bound(node, Node::Zero, span);
        differences.bound(Node::Zero, node, span);
    }
    for &(x, y, c) in bounds {
        differences.bound(x, y, c);
    }
    let meeting: Vec<FxHashMap<Node, i64>> = assignments(&nodes, span).into_iter().filter(|values| brute(bounds, values)).collect();
    let all: Vec<Node> = std::iter::once(Node::Zero).chain(nodes).collect();
    for &x in &all {
        for &y in &all {
            for c in -2 * span - 1..=2 * span {
                let implied = meeting.iter().all(|values| values[&x] - values[&y] <= c);
                if differences.holds(x, y, c) != implied {
                    return Some((x, y, c));
                }
            }
        }
    }
    None
}

fn scope_answers(bounds: &[(Node, Node, i64)]) -> Result<(), String> {
    match first_wrong_answer(bounds, 3) {
        None => Ok(()),
        Some(wrong) => Err(format!("under {bounds:?} the scope's answer to {wrong:?} differs from every assignment meeting the bounds")),
    }
}

fn scope_case(case: usize) -> Result<(), String> {
    let v = |n: u32| Node::Value(n);
    let bounds = match case {
        0 => vec![(v(1), Node::Zero, 2), (Node::Zero, v(1), 1), (v(2), v(1), -1), (v(3), v(2), 0)],
        1 => vec![(v(1), v(2), 1), (v(2), v(3), 1), (v(3), v(1), -2), (Node::Zero, v(3), 0)],
        _ => vec![(v(1), v(2), -1), (v(2), v(1), 0)],
    };
    scope_answers(&bounds)
}

fn forgetful_scope() -> Result<(), String> {
    let v = |n: u32| Node::Value(n);
    let stated = [(v(1), Node::Zero, 2), (Node::Zero, v(1), 1), (v(2), v(1), -1), (v(3), v(2), 0)];
    let mut forgetful = Differences::default();
    for &(x, y, c) in &stated[..3] {
        forgetful.bound(x, y, c);
    }
    let meeting: Vec<FxHashMap<Node, i64>> = assignments(&[v(1), v(2), v(3)], 3).into_iter().filter(|values| brute(&stated, values)).collect();
    let implied = meeting.iter().all(|values| values[&v(3)] - values[&Node::Zero] <= 1);
    match forgetful.holds(v(3), Node::Zero, 1) == implied {
        true => Ok(()),
        false => Err("a scope missing v3 <= v2 cannot show v3 <= 1, which every assignment meeting all four bounds meets".to_string()),
    }
}
```

seed Differences::holds {
    make scope_case(0)
    make scope_case(1)
    make scope_case(2)
    break forgetful_scope()
}
