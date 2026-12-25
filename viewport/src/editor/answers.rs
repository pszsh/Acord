use std::collections::HashMap;

use acord_core::tree::Tree;

use super::types::{Anchor, ComputedTree, InlineResult, ResultKind, ERROR_PREFIX, RESULT_PREFIX};
use crate::selection::BlockId;

/// what a host shows beside an evaluation line
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Tree(Tree),
    Text(String),
    Error { said: String, detail: Option<String> },
}

impl super::EditorState {
    /// answers for a host's own pages, by the evaluation line each belongs to; nothing on them is compiled
    pub fn set_answers(&mut self, answers: HashMap<String, Answer>) {
        self.answers = answers;
        self.eval_dirty = true;
    }

    pub(super) fn place_answers(&mut self, code: &str, boundaries: &[(usize, BlockId)]) {
        for (at, line) in code.lines().enumerate() {
            let Some(answer) = self.answers.get(line.trim()).cloned() else { continue };
            let anchor = Self::map_line_to_anchor(boundaries, at);
            match answer {
                Answer::Tree(mut tree) => {
                    self.apply_tree_folds(&anchor, &mut tree);
                    self.frame_if_reshaped(&anchor, &tree);
                    self.computed_trees.push(ComputedTree { anchor, tree });
                }
                Answer::Text(text) => self.answered(anchor, format!("{RESULT_PREFIX}{text}"), ResultKind::Value),
                Answer::Error { said, detail } => {
                    let in_full = self.expanded_errors.contains(&(anchor.block_id, anchor.after_line));
                    let told = match detail.filter(|_| in_full) {
                        Some(detail) => format!("{ERROR_PREFIX}{said}\n{detail}"),
                        None => format!("{ERROR_PREFIX}{said}"),
                    };
                    self.answered(anchor, told, ResultKind::Error);
                }
            }
        }
    }

    fn answered(&mut self, anchor: Anchor, text: String, kind: ResultKind) {
        self.eval_results.push(InlineResult { anchor, text, source: None, kind, page: None });
    }

    fn apply_tree_folds(&self, anchor: &Anchor, tree: &mut Tree) {
        for ((block_id, after_line, path), folded) in &self.tree_folds {
            if *block_id == anchor.block_id
                && *after_line == anchor.after_line
                && let Some(node) = tree.at_mut(path)
            {
                node.folded = *folded;
            }
        }
    }

    fn frame_if_reshaped(&mut self, anchor: &Anchor, tree: &Tree) {
        if !tree.is_diagram() {
            return;
        }
        let id = self.ids.graph_for(anchor);
        let shape: Vec<(String, Vec<usize>)> = tree.nodes.iter().map(|n| (n.label.clone(), n.links.clone())).collect();
        if self.shapes.get(&id) != Some(&shape) {
            self.shapes.insert(id.clone(), shape);
            self.pending_frames.push(id);
        }
    }
}
