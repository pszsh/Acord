use crate::score::bonus;

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

pub type Check = fn() -> Result<(), String>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Seed,
    Branch,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Seed => "seed",
            Kind::Branch => "branch",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NodeId(pub usize);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GrowthId(pub usize);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Growth(usize),
    Connector(usize),
}

pub struct Node {
    pub label: String,
    pub level: usize,
    pub grown_by: Option<usize>,
}

pub struct Growth {
    pub name: &'static str,
    pub host: usize,
    pub on: Option<usize>,
    pub passing: Check,
    pub failing: Check,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    Growth(GrowthId),
    Node(NodeId),
}

impl From<GrowthId> for Item {
    fn from(g: GrowthId) -> Item {
        Item::Growth(g)
    }
}

impl From<NodeId> for Item {
    fn from(n: NodeId) -> Item {
        Item::Node(n)
    }
}

pub struct Joined {
    pub label: String,
    pub growths: Vec<usize>,
    pub made_by: Option<usize>,
    pub level: usize,
}

pub struct Connector {
    pub name: &'static str,
    pub joins: Vec<Joined>,
    pub passing: Check,
    pub failing: Vec<Check>,
    pub produces: usize,
}

impl Connector {
    pub fn deepest(&self) -> usize {
        self.joins.iter().map(|j| j.level).max().unwrap_or(0)
    }

    pub fn credit(&self) -> f64 {
        self.joins.len() as f64 * bonus(self.deepest())
    }
}

#[derive(Default)]
pub struct Tests {
    pub nodes: Vec<Node>,
    pub growths: Vec<Growth>,
    pub connectors: Vec<Connector>,
    pub order: Vec<Step>,
}

impl Tests {
    pub fn new() -> Tests {
        Tests::default()
    }

    pub fn root(&mut self, function: &str) -> NodeId {
        self.nodes.push(Node { label: function.to_string(), level: 0, grown_by: None });
        NodeId(self.nodes.len() - 1)
    }

    pub fn grow(&mut self, on: impl Into<Item>, name: &'static str, passing: Check, failing: Check) -> GrowthId {
        let growth = match on.into() {
            Item::Node(host) => {
                assert!(host.0 < self.nodes.len(), "{name} hangs off a node from another tests");
                Growth { name, host: host.0, on: None, passing, failing }
            }
            Item::Growth(under) => {
                assert!(under.0 < self.growths.len(), "{name} builds on a test from another tests");
                Growth { name, host: self.growths[under.0].host, on: Some(under.0), passing, failing }
            }
        };
        self.push(growth)
    }

    fn push(&mut self, growth: Growth) -> GrowthId {
        self.growths.push(growth);
        let id = self.growths.len() - 1;
        self.order.push(Step::Growth(id));
        GrowthId(id)
    }

    pub fn join(&mut self, name: &'static str, items: &[Item], passing: Check, failing: &[Check]) -> NodeId {
        assert!(
            items.len() >= 2,
            "{name} joins {} item{}; two is the fewest that can be joined",
            items.len(),
            plural(items.len())
        );
        assert!(
            items.len() == failing.len(),
            "{name} joins {} item{} and carries {} breaking case{}; there must be one for each",
            items.len(),
            plural(items.len()),
            failing.len(),
            plural(failing.len())
        );
        let joins: Vec<Joined> = items.iter().map(|item| self.joined(*item)).collect();
        let level = joins.iter().map(|j| j.level).max().unwrap_or(0) + 1;
        self.nodes.push(Node { label: name.to_string(), level, grown_by: Some(self.connectors.len()) });
        let produces = self.nodes.len() - 1;
        self.connectors.push(Connector { name, joins, passing, failing: failing.to_vec(), produces });
        self.order.push(Step::Connector(self.connectors.len() - 1));
        NodeId(produces)
    }

    fn joined(&self, item: Item) -> Joined {
        match item {
            Item::Growth(g) => Joined {
                label: self.growths[g.0].name.to_string(),
                growths: vec![g.0],
                made_by: None,
                level: self.level_of(g),
            },
            Item::Node(n) => {
                let node = &self.nodes[n.0];
                Joined {
                    label: node.label.clone(),
                    growths: (0..self.growths.len()).filter(|g| self.growths[*g].host == n.0).collect(),
                    made_by: node.grown_by,
                    level: node.level,
                }
            }
        }
    }

    pub fn kind_of(&self, step: Step) -> Kind {
        match step {
            Step::Connector(_) => Kind::Branch,
            Step::Growth(_) => Kind::Seed,
        }
    }

    pub fn level_of(&self, growth: GrowthId) -> usize {
        self.nodes[self.growths[growth.0].host].level
    }

    pub fn seeds(&self) -> usize {
        self.nodes.iter().filter(|n| n.grown_by.is_none()).count()
    }
}
