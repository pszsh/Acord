//! Central selection model addressing every selectable element via NodePath.

pub type BlockId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextPos {
    pub line: usize,
    pub col: usize,
}

impl TextPos {
    pub const ZERO: Self = TextPos { line: 0, col: 0 };
}

/// address of a selectable element inside a block, variant set depends on block kind.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum InnerPath {
    Whole,
    Line(usize),
    LineRange { start: TextPos, end: TextPos },
    Cell { row: usize, col: usize },
    CellRect { r0: usize, c0: usize, r1: usize, c1: usize },
    Row(usize),
    Col(usize),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NodePath {
    pub block_id: BlockId,
    pub inner: InnerPath,
}

impl NodePath {
    pub fn block(block_id: BlockId) -> Self {
        Self { block_id, inner: InnerPath::Whole }
    }

    pub fn line(block_id: BlockId, line: usize) -> Self {
        Self { block_id, inner: InnerPath::Line(line) }
    }

    pub fn cell(block_id: BlockId, row: usize, col: usize) -> Self {
        Self { block_id, inner: InnerPath::Cell { row, col } }
    }
}

/// single selection state for the entire document.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Selection {
    #[default]
    None,
    Caret(NodePath),
    Range { anchor: NodePath, head: NodePath },
    Set(Vec<NodePath>),
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        matches!(self, Selection::None)
    }

    /// point-equality membership check against the selection endpoints.
    pub fn contains_path(&self, path: &NodePath) -> bool {
        match self {
            Selection::None => false,
            Selection::Caret(p) => p == path,
            Selection::Range { anchor, head } => anchor == path || head == path,
            Selection::Set(paths) => paths.iter().any(|p| p == path),
        }
    }

    /// true when any path in the selection belongs to the given block.
    pub fn touches_block(&self, block_id: BlockId) -> bool {
        match self {
            Selection::None => false,
            Selection::Caret(p) => p.block_id == block_id,
            Selection::Range { anchor, head } => {
                anchor.block_id == block_id || head.block_id == block_id
            }
            Selection::Set(paths) => paths.iter().any(|p| p.block_id == block_id),
        }
    }
}
