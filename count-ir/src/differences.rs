use cranelift_codegen::{FxHashMap, FxHashSet};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Node {
    Zero,
    Value(u32),
    Length(u32),
    Capacity(u32),
    Float(u32),
    FloatConst(u64),
    Sum(u32),
}

#[derive(Clone, Debug, Default)]
pub struct Differences {
    bounds: Vec<(Node, Node, i64)>,
    index: FxHashMap<Node, usize>,
    nodes: Vec<Node>,
    forward: Vec<Vec<(usize, i128)>>,
    backward: Vec<Vec<(usize, i128)>>,
    potential: Vec<i128>,
    broken: Option<usize>,
    scratch: std::cell::RefCell<Scratch>,
}

#[derive(Clone, Debug, Default)]
struct Scratch {
    distance: Vec<i128>,
    stamp: Vec<u32>,
    round: u32,
    touched: Vec<usize>,
    heap: BinaryHeap<Reverse<(i128, usize)>>,
}

pub fn clamped(d: i128) -> i64 {
    d.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

impl Differences {
    pub fn mark(&self) -> usize {
        self.bounds.len()
    }

    pub fn restore(&mut self, mark: usize) {
        while self.bounds.len() > mark {
            let (x, y, _) = self.bounds.pop().expect("a bound is stated past the mark");
            self.forward[self.index[&y]].pop();
            self.backward[self.index[&x]].pop();
        }
        if self.broken.is_some_and(|at| at >= mark) {
            self.broken = None;
        }
    }

    pub fn bound(&mut self, x: Node, y: Node, c: i64) {
        if x == y {
            if c < 0 && self.broken.is_none() {
                self.bounds.push((x, y, c));
                let at = self.node(x);
                self.forward[at].push((at, i128::from(c)));
                self.backward[at].push((at, i128::from(c)));
                self.broken = Some(self.bounds.len() - 1);
            }
            return;
        }
        let (to, from) = (self.node(x), self.node(y));
        let covered = match self.forward[from].len() <= self.backward[to].len() {
            true => self.forward[from].iter().any(|&(next, weight)| next == to && weight <= i128::from(c)),
            false => self.backward[to].iter().any(|&(prev, weight)| prev == from && weight <= i128::from(c)),
        };
        if covered {
            return;
        }
        self.bounds.push((x, y, c));
        self.forward[from].push((to, i128::from(c)));
        self.backward[to].push((from, i128::from(c)));
        let lowered = self.potential[from] + i128::from(c);
        if self.broken.is_none() && lowered < self.potential[to] && !self.lower(to, lowered, from) {
            self.broken = Some(self.bounds.len() - 1);
        }
    }

    fn node(&mut self, node: Node) -> usize {
        if let Some(&at) = self.index.get(&node) {
            return at;
        }
        let at = self.nodes.len();
        self.index.insert(node, at);
        self.nodes.push(node);
        self.forward.push(Vec::new());
        self.backward.push(Vec::new());
        self.potential.push(0);
        at
    }

    fn lower(&mut self, start: usize, start_potential: i128, source: usize) -> bool {
        let drop = start_potential - self.potential[start];
        let mut lifted: FxHashMap<usize, i128> = FxHashMap::default();
        let mut settled: FxHashSet<usize> = FxHashSet::default();
        let mut lowered: Vec<(usize, i128)> = Vec::new();
        let mut heap = BinaryHeap::new();
        lifted.insert(start, 0);
        heap.push(Reverse((0i128, start)));
        while let Some(Reverse((reached, at))) = heap.pop() {
            if reached >= -drop {
                break;
            }
            if !settled.insert(at) {
                continue;
            }
            if at == source {
                return false;
            }
            lowered.push((at, self.potential[at] + reached + drop));
            for &(next, weight) in &self.forward[at] {
                let candidate = reached + weight + self.potential[at] - self.potential[next];
                if candidate < -drop && lifted.get(&next).is_none_or(|&known| candidate < known) {
                    lifted.insert(next, candidate);
                    heap.push(Reverse((candidate, next)));
                }
            }
        }
        for (node, potential) in lowered {
            self.potential[node] = potential;
        }
        true
    }

    fn travel(&self, from: usize, reversed: bool, budget: usize) -> Vec<(usize, i128)> {
        let adjacency = if reversed { &self.backward } else { &self.forward };
        let mut scratch = self.scratch.borrow_mut();
        let Scratch { distance, stamp, round, touched, heap } = &mut *scratch;
        if distance.len() < self.nodes.len() {
            distance.resize(self.nodes.len(), 0);
            stamp.resize(self.nodes.len(), 0);
        }
        *round = round.wrapping_add(1);
        if *round == 0 {
            stamp.iter_mut().for_each(|s| *s = 0);
            *round = 1;
        }
        let round = *round;
        touched.clear();
        heap.clear();
        let mut settled = 0usize;
        distance[from] = 0;
        stamp[from] = round;
        touched.push(from);
        heap.push(Reverse((0i128, from)));
        while let Some(Reverse((reached, at))) = heap.pop() {
            if reached > distance[at] {
                continue;
            }
            settled += 1;
            if settled > budget {
                break;
            }
            for &(next, weight) in &adjacency[at] {
                let lifted = match reversed {
                    false => weight + self.potential[at] - self.potential[next],
                    true => weight + self.potential[next] - self.potential[at],
                };
                let candidate = reached + lifted;
                if stamp[next] != round || candidate < distance[next] {
                    if stamp[next] != round {
                        stamp[next] = round;
                        touched.push(next);
                    }
                    distance[next] = candidate;
                    heap.push(Reverse((candidate, next)));
                }
            }
        }
        touched.iter().map(|&at| (at, distance[at])).collect()
    }

    fn travel_until(&self, from: usize, reversed: bool, to: usize, budget: usize) -> Option<i128> {
        let adjacency = if reversed { &self.backward } else { &self.forward };
        let mut scratch = self.scratch.borrow_mut();
        let Scratch { distance, stamp, round, heap, .. } = &mut *scratch;
        if distance.len() < self.nodes.len() {
            distance.resize(self.nodes.len(), 0);
            stamp.resize(self.nodes.len(), 0);
        }
        *round = round.wrapping_add(1);
        if *round == 0 {
            stamp.iter_mut().for_each(|s| *s = 0);
            *round = 1;
        }
        let round = *round;
        heap.clear();
        let mut settled = 0usize;
        distance[from] = 0;
        stamp[from] = round;
        heap.push(Reverse((0i128, from)));
        while let Some(Reverse((reached, at))) = heap.pop() {
            if reached > distance[at] {
                continue;
            }
            if at == to {
                return Some(reached);
            }
            settled += 1;
            if settled > budget {
                break;
            }
            for &(next, weight) in &adjacency[at] {
                let lifted = match reversed {
                    false => weight + self.potential[at] - self.potential[next],
                    true => weight + self.potential[next] - self.potential[at],
                };
                let candidate = reached + lifted;
                if stamp[next] != round || candidate < distance[next] {
                    stamp[next] = round;
                    distance[next] = candidate;
                    heap.push(Reverse((candidate, next)));
                }
            }
        }
        (stamp[to] == round).then(|| distance[to])
    }

    fn grounded(&self, from: usize, reversed: bool, to: usize, lifted: i128) -> i128 {
        match reversed {
            false => lifted - self.potential[from] + self.potential[to],
            true => lifted + self.potential[from] - self.potential[to],
        }
    }

    pub fn holds(&self, x: Node, y: Node, c: i64) -> bool {
        if self.broken.is_some() {
            return true;
        }
        if x == y {
            return c >= 0;
        }
        if let (Some(&to), Some(&from)) = (self.index.get(&x), self.index.get(&y))
            && self.forward[from].iter().any(|&(next, weight)| next == to && weight <= i128::from(c))
        {
            return true;
        }
        self.tightest(x, y).is_some_and(|tightest| tightest <= c)
    }

    pub fn tightest(&self, x: Node, y: Node) -> Option<i64> {
        self.tightest_within(x, y, usize::MAX)
    }

    fn to_zero(&self, node: Node, upper: bool, budget: usize) -> Option<i128> {
        if node == Node::Zero {
            return Some(0);
        }
        let (&at, &zero) = (self.index.get(&node)?, self.index.get(&Node::Zero)?);
        match upper {
            true => {
                let lifted = self.travel_until(at, true, zero, budget)?;
                Some(self.grounded(at, true, zero, lifted))
            }
            false => {
                let lifted = self.travel_until(at, false, zero, budget)?;
                Some(-self.grounded(at, false, zero, lifted))
            }
        }
    }

    pub fn tightest_within(&self, x: Node, y: Node, budget: usize) -> Option<i64> {
        if self.broken.is_some() {
            return Some(i64::MIN);
        }
        if x == y {
            return Some(0);
        }
        let direct = self.searched(x, y, budget);
        let through_zero = match (x, y) {
            (Node::Zero, _) | (_, Node::Zero) => None,
            _ => self.to_zero(x, true, budget).zip(self.to_zero(y, false, budget)).map(|(most, least)| clamped(most - least)),
        };
        match (direct, through_zero) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn searched(&self, x: Node, y: Node, budget: usize) -> Option<i64> {
        let (&to, &from) = (self.index.get(&x)?, self.index.get(&y)?);
        match self.backward[to].len() < self.forward[from].len() {
            true => {
                let lifted = self.travel_until(to, true, from, budget)?;
                Some(clamped(self.grounded(to, true, from, lifted)))
            }
            false => {
                let lifted = self.travel_until(from, false, to, budget)?;
                Some(clamped(self.grounded(from, false, to, lifted)))
            }
        }
    }

    pub fn holds_within(&self, x: Node, y: Node, c: i64, budget: usize) -> bool {
        if self.broken.is_some() {
            return true;
        }
        if x == y {
            return c >= 0;
        }
        if let (Some(&to), Some(&from)) = (self.index.get(&x), self.index.get(&y)) {
            let direct = match self.forward[from].len() <= self.backward[to].len() {
                true => self.forward[from].iter().any(|&(next, weight)| next == to && weight <= i128::from(c)),
                false => self.backward[to].iter().any(|&(prev, weight)| prev == from && weight <= i128::from(c)),
            };
            if direct {
                return true;
            }
        }
        self.tightest_within(x, y, budget).is_some_and(|tightest| tightest <= c)
    }

    pub fn since(&self, mark: usize) -> &[(Node, Node, i64)] {
        &self.bounds[mark.min(self.bounds.len())..]
    }

    pub fn consistent(&self) -> bool {
        self.broken.is_none()
    }

    pub fn adjacent(&self, start: Node, reversed: bool) -> Vec<(Node, i64)> {
        let Some(&from) = self.index.get(&start).filter(|_| self.broken.is_none()) else {
            return Vec::new();
        };
        let adjacency = if reversed { &self.backward } else { &self.forward };
        adjacency[from].iter().map(|&(next, weight)| (self.nodes[next], clamped(weight))).collect()
    }

    pub fn reach(&self, start: Node, reversed: bool, budget: usize) -> Vec<(Node, i64)> {
        let Some(&from) = self.index.get(&start).filter(|_| self.broken.is_none()) else {
            return Vec::new();
        };
        let mut reached: Vec<(Node, i64)> = self
            .travel(from, reversed, budget)
            .into_iter()
            .map(|(to, lifted)| (self.nodes[to], clamped(self.grounded(from, reversed, to, lifted))))
            .collect();
        reached.sort();
        reached
    }
}
