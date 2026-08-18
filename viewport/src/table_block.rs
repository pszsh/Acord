use iced_wgpu::core::widget::Id as WidgetId;
use iced_wgpu::core::text::Wrapping;
use iced_wgpu::core::{
    Background, Border, Color, Element, Font, Length, Padding, Point, Shadow, Theme,
};
use iced_widget::button;
use iced_widget::container;
use iced_widget::text;
use iced_widget::text_input;
use iced_widget::MouseArea;
use iced_wgpu::core::mouse::Interaction;

use crate::block::{Block, BlockCommand, LayeredView, ViewCtx};
use crate::oklab;
use crate::palette;
use crate::selection::{BlockId, InnerPath};
use crate::syntax::EDITOR_FONT;

const MIN_COL_WIDTH: f32 = 60.0;
const DEFAULT_COL_WIDTH: f32 = 120.0;
const AUTO_FIT_MAX: f32 = 600.0;
const APPROX_CHAR_W: f32 = 7.8;
const CELL_PADDING: Padding = Padding {
    top: 2.0,
    right: 8.0,
    bottom: 2.0,
    left: 8.0,
};
const ROW_NUMBER_WIDTH: f32 = 26.0;
const PLUS_BUTTON_THICKNESS: f32 = 14.0;
const ROW_HEIGHT_ESTIMATE: f32 = 23.0;
const MIN_ROW_HEIGHT: f32 = 18.0;
const ROW_RESIZE_HANDLE_HEIGHT: f32 = 3.0;
const CELL_GAP_Y: f32 = 2.0;

#[derive(Debug, Clone, Copy)]
pub enum ReorderDrag {
    Column { from: usize, target: usize, start_x: f32 },
    Row { from: usize, target: usize, start_y: f32 },
}

/// modifier-derived operation applied to the selection on click or drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionMode {
    Replace,
    Toggle,
    Extend,
    Subtract,
}

#[derive(Debug, Clone)]
pub enum TableMessage {
    CellChanged(usize, usize, String),
    FocusCell(usize, usize),
    /// single-cell selection without entering edit mode.
    SelectCell(usize, usize),
    /// double-click enters edit mode on the cell.
    EditCell(usize, usize),
    DeleteTable,
    /// selects the whole table (corner-cell click).
    SelectAll,
    /// empties every cell's content, preserving row/column structure.
    ClearAll,
    ContextMenu(usize, usize),
    /// drag-select extension: expands the rectangle to the entered cell.
    CellEnter(usize, usize),
    AddRow,
    AddColumn,
    InsertRowAbove,
    InsertRowBelow,
    DeleteRow,
    InsertColLeft,
    InsertColRight,
    DeleteCol,
    CursorMove(f32, f32),
    BeginColResize(usize),
    BeginRowResize(usize),
    BeginColReorder(usize),
    BeginRowReorder(usize),
    EndDrag,
    /// double-click auto-fits column width to content at given font_size.
    AutoFitCol(usize, f32),
    ToggleWrap,
    OpenSpillover(usize, usize),
    CloseSpillover,
    /// cycles column sort: Neutral -> Asc -> Desc -> Neutral.
    CycleSort(usize),
    PromoteCornerPress,
    PromoteCornerRelease,
    ToggleCheck(usize),
    ToggleCheckAll,
}

pub fn parse_check_cell(s: &str) -> Option<bool> {
    let t = s.trim();
    let inner = t.strip_prefix('[')?.strip_suffix(']')?;
    if inner.chars().all(|c| c == ' ') {
        return Some(false);
    }
    if inner.trim().eq_ignore_ascii_case("x") {
        return Some(true);
    }
    None
}

fn write_check_cell(checked: bool) -> String {
    match checked {
        true => "[x]".to_string(),
        false => "[ ]".to_string(),
    }
}

/// table block owning all per-table mutable state (rows, widths, focus, drags, selection).
pub struct TableBlock {
    pub id: BlockId,
    pub start_line: usize,
    pub table_name: Option<String>,
    pub rows: Vec<Vec<String>>,
    pub col_widths: Vec<f32>,
    pub row_heights: Vec<Option<f32>>,
    /// preserved across blur for keyboard shortcut targeting.
    pub focused_cell: Option<(usize, usize)>,
    pub is_active: bool,
    pub table_selected: bool,
    pub read_only: bool,
    pub is_eval_result: bool,
    pub resize_drag: Option<(usize, Option<f32>)>,
    pub row_resize_drag: Option<(usize, Option<f32>)>,
    pub reorder_drag: Option<ReorderDrag>,
    pub selection: std::collections::HashSet<(usize, usize)>,
    pub selection_anchor: Option<(usize, usize)>,
    pub drag_select_start: Option<(usize, usize)>,
    pub drag_select_mode: Option<SelectionMode>,
    /// selection snapshot at drag start, prevents compounding on rectangle redraws.
    pub drag_select_baseline: std::collections::HashSet<(usize, usize)>,
    pub last_cursor_x: f32,
    pub last_cursor_y: f32,
    /// composite sort keys, first entry dominant, later entries break ties.
    pub sort_priority: Vec<(usize, SortDir)>,
    pub wrap: bool,
    pub spillover: Option<(usize, usize)>,
    /// dwell timer for hover-to-spillover, cleared on any interaction.
    pub hover_armed: Option<(usize, usize, std::time::Instant)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDir { Asc, Desc }

impl TableBlock {
    pub fn new(id: BlockId, rows: Vec<Vec<String>>, start_line: usize) -> Self {
        Self::build(id, rows, start_line, false, None)
    }

    pub fn new_eval(id: BlockId, rows: Vec<Vec<String>>, start_line: usize) -> Self {
        Self::build(id, rows, start_line, true, None)
    }

    fn build(
        id: BlockId,
        rows: Vec<Vec<String>>,
        start_line: usize,
        is_eval_result: bool,
        col_widths_override: Option<Vec<f32>>,
    ) -> Self {
        let col_count = rows.iter().map(|r| r.len()).max().unwrap_or(0);
        let col_widths = col_widths_override.unwrap_or_else(|| {
            if is_eval_result {
                (0..col_count)
                    .map(|ci| {
                        let max_len = rows
                            .iter()
                            .map(|r| r.get(ci).map(|s| s.len()).unwrap_or(0))
                            .max()
                            .unwrap_or(0);
                        ((max_len as f32) * 9.0).max(MIN_COL_WIDTH).min(300.0)
                    })
                    .collect()
            } else {
                (0..col_count)
                    .map(|ci| {
                        fit_width(&rows, ci, APPROX_CHAR_W)
                            .max(DEFAULT_COL_WIDTH)
                            .min(AUTO_FIT_MAX)
                    })
                    .collect()
            }
        });
        let row_count = rows.len();
        Self {
            id,
            start_line,
            table_name: None,
            rows,
            col_widths,
            row_heights: vec![None; row_count],
            focused_cell: None,
            is_active: false,
            table_selected: false,
            read_only: is_eval_result,
            is_eval_result,
            resize_drag: None,
            row_resize_drag: None,
            reorder_drag: None,
            selection: std::collections::HashSet::new(),
            selection_anchor: None,
            drag_select_start: None,
            drag_select_mode: None,
            drag_select_baseline: std::collections::HashSet::new(),
            last_cursor_x: 0.0,
            last_cursor_y: 0.0,
            sort_priority: Vec::new(),
            wrap: true,
            spillover: None,
            hover_armed: None,
        }
    }

    /// triggers spillover popup after 3s hover dwell on a clipped cell.
    pub fn check_hover_spillover(&mut self) -> bool {
        if self.wrap { self.hover_armed = None; return false; }
        let Some((r, c, started)) = self.hover_armed else { return false; };
        if started.elapsed().as_millis() < 3000 { return false; }
        if self.spillover == Some((r, c)) { self.hover_armed = None; return false; }
        if r >= self.rows.len() || c >= self.col_widths.len() {
            self.hover_armed = None;
            return false;
        }
        self.spillover = Some((r, c));
        self.hover_armed = None;
        true
    }

    /// true when a hover dwell timer needs vsync ticks.
    pub fn has_pending_hover(&self) -> bool {
        !self.wrap && self.hover_armed.is_some()
    }

    /// builds a TSV clipboard payload from the current cell selection.
    pub fn copy_selection_payload(&self) -> Option<String> {
        if self.selection.is_empty() {
            return None;
        }
        if self.selection.len() == 1 {
            let &(r, c) = self.selection.iter().next()?;
            return self.rows.get(r).and_then(|row| row.get(c)).cloned();
        }
        let r_min = self.selection.iter().map(|&(r, _)| r).min()?;
        let r_max = self.selection.iter().map(|&(r, _)| r).max()?;
        let c_min = self.selection.iter().map(|&(_, c)| c).min()?;
        let c_max = self.selection.iter().map(|&(_, c)| c).max()?;
        let mut lines: Vec<String> = Vec::with_capacity(r_max - r_min + 1);
        for r in r_min..=r_max {
            let mut cells: Vec<String> = Vec::with_capacity(c_max - c_min + 1);
            for c in c_min..=c_max {
                let cell = if self.selection.contains(&(r, c)) {
                    self.rows.get(r).and_then(|row| row.get(c)).cloned().unwrap_or_default()
                } else {
                    String::new()
                };
                cells.push(cell);
            }
            lines.push(cells.join("\t"));
        }
        Some(lines.join("\n"))
    }

    /// resizes column to fit widest cell content at the given font_size.
    pub fn auto_fit_col(&mut self, col: usize, font_size: f32) {
        if col >= self.col_widths.len() { return; }
        self.col_widths[col] = fit_width(&self.rows, col, font_size * 0.6)
            .max(MIN_COL_WIDTH)
            .min(AUTO_FIT_MAX);
    }

    /// cycles sort state for a column: Neutral -> Asc -> Desc -> Neutral.
    pub fn cycle_sort(&mut self, col: usize) {
        if let Some(idx) = self.sort_priority.iter().position(|(c, _)| *c == col) {
            match self.sort_priority[idx].1 {
                SortDir::Asc => self.sort_priority[idx].1 = SortDir::Desc,
                SortDir::Desc => { self.sort_priority.remove(idx); }
            }
        } else {
            self.sort_priority.push((col, SortDir::Asc));
        }
        self.apply_sort();
    }

    /// returns sort direction and priority index for a column, if sorted.
    pub fn sort_state_for(&self, col: usize) -> Option<(SortDir, usize)> {
        self.sort_priority.iter().enumerate().find_map(|(i, (c, d))| {
            if *c == col { Some((*d, i)) } else { None }
        })
    }

    /// stable-sorts data rows (below the header) by the composite sort keys.
    pub fn apply_sort(&mut self) {
        if self.sort_priority.is_empty() || self.rows.len() <= 2 { return; }
        let priority = self.sort_priority.clone();
        let (_, tail) = self.rows.split_at_mut(1);
        tail.sort_by(|a, b| {
            for (col, dir) in &priority {
                let av = a.get(*col).map(|s| s.as_str()).unwrap_or("");
                let bv = b.get(*col).map(|s| s.as_str()).unwrap_or("");
                let ord = compare_alphanumeric(av, bv);
                let ord = if *dir == SortDir::Desc { ord.reverse() } else { ord };
                if ord != std::cmp::Ordering::Equal { return ord; }
            }
            std::cmp::Ordering::Equal
        });
    }

    pub fn col_count(&self) -> usize {
        self.col_widths.len()
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// applies a modifier-aware cell click, arming drag-select with a baseline snapshot.
    pub fn apply_click_selection(&mut self, row: usize, col: usize, mode: SelectionMode) {
        let baseline = self.selection.clone();

        match mode {
            SelectionMode::Replace => {
                self.selection.clear();
                self.selection.insert((row, col));
                self.selection_anchor = Some((row, col));
            }
            SelectionMode::Toggle => {
                if self.selection.contains(&(row, col)) {
                    self.selection.remove(&(row, col));
                    if self.selection.is_empty() {
                        self.selection_anchor = None;
                    }
                } else {
                    self.selection.insert((row, col));
                    if self.selection_anchor.is_none() {
                        self.selection_anchor = Some((row, col));
                    }
                }
            }
            SelectionMode::Extend => {
                self.selection.insert((row, col));
                if self.selection_anchor.is_none() {
                    self.selection_anchor = Some((row, col));
                }
            }
            SelectionMode::Subtract => {
                self.selection.remove(&(row, col));
                if self.selection.is_empty() {
                    self.selection_anchor = None;
                }
            }
        }
        self.focused_cell = Some((row, col));
        self.is_active = true;
        self.table_selected = false;

        self.drag_select_start = Some((row, col));
        self.drag_select_mode = Some(mode);
        self.drag_select_baseline = baseline;
    }

    /// extends the drag-rectangle to (row, col), recomputing selection from baseline.
    pub fn apply_drag_to(&mut self, row: usize, col: usize) {
        let Some(start) = self.drag_select_start else { return };
        let Some(mode) = self.drag_select_mode else { return };

        let (r0, r1) = (start.0.min(row), start.0.max(row));
        let (c0, c1) = (start.1.min(col), start.1.max(col));
        let mut rect: std::collections::HashSet<(usize, usize)> =
            std::collections::HashSet::new();
        for ri in r0..=r1 {
            for ci in c0..=c1 {
                if ri < self.rows.len() && ci < self.col_widths.len() {
                    rect.insert((ri, ci));
                }
            }
        }

        self.selection = match mode {
            SelectionMode::Replace => rect,
            SelectionMode::Toggle => {
                // baseline XOR rect
                let mut s = self.drag_select_baseline.clone();
                for cell in rect {
                    if s.contains(&cell) {
                        s.remove(&cell);
                    } else {
                        s.insert(cell);
                    }
                }
                s
            }
            SelectionMode::Extend => {
                // baseline UNION rect
                let mut s = self.drag_select_baseline.clone();
                s.extend(rect);
                s
            }
            SelectionMode::Subtract => {
                // baseline DIFFERENCE rect
                let mut s = self.drag_select_baseline.clone();
                for cell in rect {
                    s.remove(&cell);
                }
                s
            }
        };

        self.focused_cell = Some((row, col));
    }

    pub fn end_drag_select(&mut self) {
        self.drag_select_start = None;
        self.drag_select_mode = None;
        self.drag_select_baseline.clear();
    }

    pub fn checkbox_col(&self) -> bool {
        self.rows
            .first()
            .and_then(|r| r.first())
            .and_then(|c| parse_check_cell(c))
            .is_some()
    }

    pub fn row_checked(&self, row: usize) -> bool {
        self.rows
            .get(row)
            .and_then(|r| r.first())
            .and_then(|c| parse_check_cell(c))
            .unwrap_or(false)
    }

    pub fn all_checked(&self) -> bool {
        self.rows.len() > 1 && (1..self.rows.len()).all(|r| self.row_checked(r))
    }

    pub fn handle(&mut self, msg: TableMessage) {
        #[cfg(debug_assertions)]
        println!("Table {:?} got message: {:?}", self.id, msg);
        match msg {
            TableMessage::CellChanged(row, col, val) => {
                if self.read_only {
                    return;
                }
                if row < self.rows.len() && col < self.rows[row].len() {
                    self.rows[row][col] = val;
                }
                self.focused_cell = Some((row, col));
            }
            TableMessage::FocusCell(row, col) => {
                self.focused_cell = Some((row, col));
            }
            TableMessage::SelectCell(row, col) => {
                self.focused_cell = Some((row, col));
                self.is_active = true;
                self.table_selected = false;
                self.hover_armed = None;
                if !self.wrap {
                    self.spillover = match self.spillover {
                        Some(prev) if prev == (row, col) => None,
                        _ => Some((row, col)),
                    };
                } else {
                    self.spillover = None;
                }
            }
            TableMessage::EditCell(row, col) => {
                self.focused_cell = Some((row, col));
                self.is_active = true;
                self.hover_armed = None;
                self.spillover = None;
            }
            TableMessage::DeleteTable => {
                if self.focused_cell.is_none() {
                    self.focused_cell = Some((0, 0));
                }
            }
            TableMessage::SelectAll => {
                self.table_selected = true;
                self.is_active = true;
                if self.focused_cell.is_none() {
                    self.focused_cell = Some((0, 0));
                }
            }
            TableMessage::ClearAll => {
                if self.read_only {
                    return;
                }
                for row in &mut self.rows {
                    for cell in row.iter_mut() {
                        cell.clear();
                    }
                }
            }
            TableMessage::ToggleCheck(row) => {
                if self.read_only || !self.checkbox_col() {
                    return;
                }
                if row == 0 || row >= self.rows.len() {
                    return;
                }
                let next = !self.row_checked(row);
                if let Some(cell) = self.rows[row].first_mut() {
                    *cell = write_check_cell(next);
                }
                self.focused_cell = Some((row, 0));
            }
            TableMessage::ToggleCheckAll => {
                if self.read_only || !self.checkbox_col() {
                    return;
                }
                let next = !self.all_checked();
                for row in 1..self.rows.len() {
                    if let Some(cell) = self.rows[row].first_mut() {
                        *cell = write_check_cell(next);
                    }
                }
                if let Some(cell) = self.rows[0].first_mut() {
                    *cell = write_check_cell(next);
                }
                self.focused_cell = Some((0, 0));
            }
            TableMessage::ContextMenu(_row, _col) => {
            }
            TableMessage::CellEnter(row, col) => {
                if self.drag_select_start.is_some() {
                    self.apply_drag_to(row, col);
                }
                if !self.wrap {
                    let already_armed = matches!(
                        self.hover_armed,
                        Some((r, c, _)) if r == row && c == col
                    );
                    if !already_armed {
                        self.hover_armed = Some((row, col, std::time::Instant::now()));
                    }
                }
            }
            TableMessage::AddRow => {
                if self.read_only {
                    return;
                }
                let cols = self.col_count();
                self.rows.push(vec![String::new(); cols]);
                self.row_heights.push(None);
            }
            TableMessage::AddColumn => {
                if self.read_only {
                    return;
                }
                self.col_widths.push(DEFAULT_COL_WIDTH);
                for row in &mut self.rows {
                    row.push(String::new());
                }
            }
            TableMessage::InsertRowAbove => {
                if self.read_only {
                    return;
                }
                let Some((fr, _)) = self.focused_cell else { return };
                let insert_at = fr.max(1).min(self.rows.len());
                let cols = self.col_count();
                self.rows.insert(insert_at, vec![String::new(); cols]);
                self.row_heights.insert(insert_at, None);
                self.focused_cell = Some((insert_at, 0));
            }
            TableMessage::InsertRowBelow => {
                if self.read_only {
                    return;
                }
                let Some((fr, _)) = self.focused_cell else { return };
                let insert_at = (fr + 1).min(self.rows.len());
                let cols = self.col_count();
                self.rows.insert(insert_at, vec![String::new(); cols]);
                self.row_heights.insert(insert_at, None);
                self.focused_cell = Some((insert_at, 0));
            }
            TableMessage::DeleteRow => {
                if self.read_only {
                    return;
                }
                let Some((fr, fc)) = self.focused_cell else { return };
                if fr == 0 || self.rows.len() <= 1 {
                    return;
                }
                self.rows.remove(fr);
                if fr < self.row_heights.len() {
                    self.row_heights.remove(fr);
                }
                let new_row_count = self.rows.len();
                let new_row = if new_row_count == 1 {
                    0
                } else {
                    fr.min(new_row_count - 1).max(1)
                };
                self.focused_cell = Some((new_row, fc));
            }
            TableMessage::InsertColLeft => {
                if self.read_only {
                    return;
                }
                let Some((fr, fc)) = self.focused_cell else { return };
                self.insert_column_at(fc);
                self.focused_cell = Some((fr, fc));
            }
            TableMessage::InsertColRight => {
                if self.read_only {
                    return;
                }
                let Some((fr, fc)) = self.focused_cell else { return };
                let at = (fc + 1).min(self.col_count());
                self.insert_column_at(at);
                self.focused_cell = Some((fr, at));
            }
            TableMessage::DeleteCol => {
                if self.read_only {
                    return;
                }
                let Some((fr, fc)) = self.focused_cell else { return };
                if self.col_count() <= 1 {
                    return;
                }
                for row in &mut self.rows {
                    if fc < row.len() {
                        row.remove(fc);
                    }
                }
                if fc < self.col_widths.len() {
                    self.col_widths.remove(fc);
                }
                let new_col = fc.min(self.col_count().saturating_sub(1));
                self.focused_cell = Some((fr, new_col));
            }
            TableMessage::CursorMove(x, y) => {
                self.last_cursor_x = x;
                self.last_cursor_y = y;
                if let Some((col, anchor_x)) = self.resize_drag {
                    if let Some(prev_x) = anchor_x {
                        if col < self.col_widths.len() {
                            self.col_widths[col] =
                                (self.col_widths[col] + (x - prev_x)).max(MIN_COL_WIDTH);
                        }
                    }
                    self.resize_drag = Some((col, Some(x)));
                }
                if let Some((row, anchor_y)) = self.row_resize_drag {
                    if let Some(prev_y) = anchor_y {
                        if row < self.rows.len() {
                            if self.row_heights.len() <= row {
                                self.row_heights.resize(row + 1, None);
                            }
                            let base = self.row_heights[row].unwrap_or(ROW_HEIGHT_ESTIMATE);
                            self.row_heights[row] = Some((base + (y - prev_y)).max(MIN_ROW_HEIGHT));
                        }
                    }
                    self.row_resize_drag = Some((row, Some(y)));
                }
                if let Some(drag) = self.reorder_drag {
                    match drag {
                        ReorderDrag::Column { from, start_x, .. } => {
                            let target = self.target_column_for_drag(from, x - start_x);
                            self.reorder_drag = Some(ReorderDrag::Column { from, target, start_x });
                        }
                        ReorderDrag::Row { from, start_y, .. } => {
                            let target = self.target_row_for_drag(from, y - start_y);
                            self.reorder_drag = Some(ReorderDrag::Row { from, target, start_y });
                        }
                    }
                }
            }
            TableMessage::BeginColResize(col) => {
                if self.read_only || col >= self.col_widths.len() {
                    return;
                }
                self.resize_drag = Some((col, None));
            }
            TableMessage::BeginRowResize(row) => {
                if self.read_only || row >= self.rows.len() {
                    return;
                }
                self.row_resize_drag = Some((row, None));
            }
            TableMessage::BeginColReorder(col) => {
                if self.read_only || col >= self.col_widths.len() {
                    return;
                }
                self.reorder_drag = Some(ReorderDrag::Column {
                    from: col,
                    target: col,
                    start_x: self.last_cursor_x,
                });
            }
            TableMessage::BeginRowReorder(row) => {
                if self.read_only || row == 0 || row >= self.rows.len() || self.rows.len() <= 2 {
                    return;
                }
                self.reorder_drag = Some(ReorderDrag::Row {
                    from: row,
                    target: row,
                    start_y: self.last_cursor_y,
                });
            }
            TableMessage::AutoFitCol(col, font_size) => {
                if self.read_only || col >= self.col_widths.len() {
                    return;
                }
                // cancels the resize drag armed by the double-click's first press
                self.resize_drag = None;
                self.auto_fit_col(col, font_size);
            }
            TableMessage::ToggleWrap => {
                if self.read_only { return; }
                self.wrap = !self.wrap;
                if self.wrap { self.spillover = None; }
            }
            TableMessage::OpenSpillover(row, col) => {
                if self.wrap { return; }
                if row < self.rows.len() && col < self.col_widths.len() {
                    self.spillover = Some((row, col));
                }
            }
            TableMessage::CloseSpillover => {
                self.spillover = None;
            }
            TableMessage::CycleSort(col) => {
                if self.read_only || col >= self.col_widths.len() {
                    return;
                }
                self.cycle_sort(col);
            }
            TableMessage::EndDrag => {
                self.resize_drag = None;
                self.row_resize_drag = None;
                if let Some(drag) = self.reorder_drag.take() {
                    match drag {
                        ReorderDrag::Column { from, target, .. } => {
                            if from != target {
                                self.move_column(from, target);
                            }
                        }
                        ReorderDrag::Row { from, target, .. } => {
                            if from != target {
                                self.move_row(from, target);
                            }
                        }
                    }
                }
                self.end_drag_select();
            }
            TableMessage::PromoteCornerPress | TableMessage::PromoteCornerRelease => {}
        }
    }

    fn target_column_for_drag(&self, from: usize, delta_x: f32) -> usize {
        let n = self.col_widths.len();
        if n == 0 || from >= n {
            return from;
        }
        if delta_x > 0.0 {
            let mut accumulated = 0.0;
            let mut target = from;
            let mut i = from + 1;
            while i < n {
                let w = self.col_widths[i];
                if delta_x > accumulated + w / 2.0 {
                    target = i;
                    accumulated += w;
                    i += 1;
                } else {
                    break;
                }
            }
            target
        } else if delta_x < 0.0 {
            let mut accumulated = 0.0;
            let mut target = from;
            let mut i = from;
            let abs_d = -delta_x;
            while i > 0 {
                i -= 1;
                let w = self.col_widths[i];
                if abs_d > accumulated + w / 2.0 {
                    target = i;
                    accumulated += w;
                } else {
                    break;
                }
            }
            target
        } else {
            from
        }
    }

    fn target_row_for_drag(&self, from: usize, delta_y: f32) -> usize {
        let n = self.rows.len();
        if n <= 2 || from == 0 {
            return from;
        }
        let row_h = ROW_HEIGHT_ESTIMATE;
        let raw_steps = (delta_y / row_h).round() as i32;
        let target_signed = (from as i32) + raw_steps;
        target_signed.max(1).min(n as i32 - 1) as usize
    }

    pub fn move_column(&mut self, from: usize, to: usize) {
        let n = self.col_widths.len();
        if n == 0 || from >= n || from == to {
            return;
        }
        let to = to.min(n - 1);
        let w = self.col_widths.remove(from);
        self.col_widths.insert(to, w);
        for row in &mut self.rows {
            if from < row.len() {
                let cell = row.remove(from);
                let to_in_row = to.min(row.len());
                row.insert(to_in_row, cell);
            }
        }
        if let Some((r, c)) = self.focused_cell {
            let new_c = if c == from {
                to
            } else if from < to && c > from && c <= to {
                c - 1
            } else if from > to && c >= to && c < from {
                c + 1
            } else {
                c
            };
            self.focused_cell = Some((r, new_c));
        }
    }

    pub fn move_row(&mut self, from: usize, to: usize) {
        let n = self.rows.len();
        if n <= 2 || from == 0 || to == 0 || from >= n || from == to {
            return;
        }
        let to = to.min(n - 1).max(1);
        let row = self.rows.remove(from);
        self.rows.insert(to, row);
        if from < self.row_heights.len() {
            let h = self.row_heights.remove(from);
            let to_h = to.min(self.row_heights.len());
            self.row_heights.insert(to_h, h);
        }
        if let Some((r, c)) = self.focused_cell {
            let new_r = if r == from {
                to
            } else if from < to && r > from && r <= to {
                r - 1
            } else if from > to && r >= to && r < from {
                r + 1
            } else {
                r
            };
            self.focused_cell = Some((new_r, c));
        }
    }

    fn insert_column_at(&mut self, at: usize) {
        let at = at.min(self.col_count());
        for row in &mut self.rows {
            if at <= row.len() {
                row.insert(at, String::new());
            } else {
                row.push(String::new());
            }
        }
        if at <= self.col_widths.len() {
            self.col_widths.insert(at, DEFAULT_COL_WIDTH);
        } else {
            self.col_widths.push(DEFAULT_COL_WIDTH);
        }
    }

    pub fn next_cell(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        let cols = self.col_count();
        let rows = self.row_count();
        if col + 1 < cols {
            Some((row, col + 1))
        } else if row + 1 < rows {
            Some((row + 1, 0))
        } else {
            None
        }
    }

    pub fn prev_cell(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        let cols = self.col_count();
        if col > 0 {
            Some((row, col - 1))
        } else if row > 0 {
            Some((row - 1, cols.saturating_sub(1)))
        } else {
            None
        }
    }

    pub fn cell_below(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        if row + 1 < self.row_count() {
            Some((row + 1, col))
        } else {
            None
        }
    }

    pub fn pending_focus_id(&self) -> Option<WidgetId> {
        self.focused_cell.map(|(r, c)| cell_id(self.id, r, c))
    }

    /// true when non-default widths, explicit row heights, or cell formulas need sidecar persistence.
    /// copies in-memory column and row sizing onto a table rebuilt from text.
    pub fn adopt_layout_from(&mut self, old: &TableBlock) {
        for (i, w) in old.col_widths.iter().enumerate() {
            if i < self.col_widths.len() {
                self.col_widths[i] = *w;
            }
        }
        for (i, h) in old.row_heights.iter().enumerate() {
            if i < self.row_heights.len() {
                self.row_heights[i] = *h;
            }
        }
        self.wrap = old.wrap;
        self.sort_priority = old.sort_priority.clone();
    }

    pub fn has_persistent_metadata(&self) -> bool {
        if self.col_widths.iter().any(|w| (*w - DEFAULT_COL_WIDTH).abs() > f32::EPSILON) {
            return true;
        }
        if self.row_heights.iter().any(|h| h.is_some()) {
            return true;
        }
        if self.rows.iter().any(|row| row.iter().any(|c| c.trim_start().starts_with("/="))) {
            return true;
        }
        false
    }
}

impl<Message: Clone + 'static> Block<Message> for TableBlock {
    fn id(&self) -> BlockId {
        self.id
    }

    fn kind_tag(&self) -> &'static str {
        "table"
    }

    fn start_line(&self) -> usize {
        self.start_line
    }

    fn set_start_line(&mut self, line: usize) {
        self.start_line = line;
    }

    fn line_count(&self) -> usize {
        // Header + separator + (rows-1) data lines = rows.len() + 1.
        if self.rows.is_empty() {
            0
        } else {
            self.rows.len() + 1
        }
    }

    fn is_eval_result(&self) -> bool {
        self.is_eval_result
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn view<'a>(&'a self, ctx: &ViewCtx<'_, Message>) -> LayeredView<'a, Message> {
        let block_idx = ctx.block_index;
        let on_table = ctx.on_table_msg;
        let on_msg = move |tmsg: TableMessage| on_table(block_idx, tmsg);

        // Pull the (row, col) currently in edit mode out of the central
        // `editing` path, but only if it points at THIS table block.
        let editing_cell: Option<(usize, usize)> = match ctx.editing {
            Some(path) if path.block_id == self.id => match &path.inner {
                InnerPath::Cell { row, col } => Some((*row, *col)),
                _ => None,
            },
            _ => None,
        };

        let element = table_view(self, editing_cell, ctx.font_size, ctx.computed_cells, on_msg);
        LayeredView::just(element)
    }

    fn to_md(&self) -> String {
        if self.is_eval_result || self.rows.is_empty() {
            return String::new();
        }
        let mut lines: Vec<String> = Vec::new();
        if let Some(header) = self.rows.first() {
            let cells: Vec<&str> = header.iter().map(|s| s.as_str()).collect();
            lines.push(format!("| {} |", cells.join(" | ")));
            let sep = header
                .iter()
                .map(|c| "-".repeat(c.len().max(3)))
                .collect::<Vec<_>>()
                .join(" | ");
            lines.push(format!("| {} |", sep));
            for row in self.rows.iter().skip(1) {
                let cells: Vec<&str> = row.iter().map(|s| s.as_str()).collect();
                lines.push(format!("| {} |", cells.join(" | ")));
            }
        }
        lines.join("\n")
    }

    fn hit_test(&self, _point: Point) -> Option<InnerPath> {
        Some(InnerPath::Whole)
    }

    fn apply(&mut self, cmd: BlockCommand) {
        match cmd {
            BlockCommand::InsertRowAbove(_row) => {
                self.handle(TableMessage::InsertRowAbove);
            }
            BlockCommand::InsertRowBelow(_row) => {
                self.handle(TableMessage::InsertRowBelow);
            }
            BlockCommand::DeleteRow(_row) => {
                self.handle(TableMessage::DeleteRow);
            }
            BlockCommand::InsertColLeft(_col) => {
                self.handle(TableMessage::InsertColLeft);
            }
            BlockCommand::InsertColRight(_col) => {
                self.handle(TableMessage::InsertColRight);
            }
            BlockCommand::DeleteCol(_col) => {
                self.handle(TableMessage::DeleteCol);
            }
            BlockCommand::SetCellValue { row, col, value } => {
                self.handle(TableMessage::CellChanged(row, col, value));
            }
            BlockCommand::ResizeCol { col, width } => {
                if col < self.col_widths.len() {
                    self.col_widths[col] = width;
                }
            }
            BlockCommand::ResizeRow { row, height } => {
                if row < self.row_heights.len() {
                    self.row_heights[row] = Some(height);
                }
            }
            BlockCommand::MoveCol { from, to } => {
                self.move_column(from, to);
            }
            BlockCommand::MoveRow { from, to } => {
                self.move_row(from, to);
            }
            _ => {}
        }
    }

    fn selectable_paths(&self) -> Box<dyn Iterator<Item = InnerPath> + '_> {
        let rows = self.rows.len();
        let cols = self.col_count();
        Box::new((0..rows).flat_map(move |r| {
            (0..cols).map(move |c| InnerPath::Cell { row: r, col: c })
        }))
    }
}

pub fn cell_id(block_id: u64, row: usize, col: usize) -> WidgetId {
    WidgetId::from(format!("table_cell_{}_{}_{}", block_id, row, col))
}

fn cell_border_for(is_eval: bool) -> Border {
    let ws = palette::widget_surface();
    Border {
        color: if is_eval { ws.eval_border } else { ws.border },
        width: 1.0,
        radius: 0.0.into(),
    }
}

fn cell_input_style_for(is_eval: bool) -> text_input::Style {
    let p = palette::current();
    let ws = palette::widget_surface();
    let fill = if is_eval { ws.eval_fill } else { ws.fill };
    text_input::Style {
        background: Background::Color(fill),
        border: cell_border_for(is_eval),
        icon: p.overlay2,
        placeholder: p.overlay0,
        value: ws.body_text,
        selection: Color { a: 0.4, ..p.blue },
    }
}

fn header_cell_style_for(is_eval: bool) -> text_input::Style {
    let p = palette::current();
    let ws = palette::widget_surface();
    let fill = if is_eval { ws.eval_fill } else { ws.fill };
    text_input::Style {
        background: Background::Color(fill),
        border: cell_border_for(is_eval),
        icon: p.overlay2,
        placeholder: p.overlay0,
        value: ws.header_accent,
        selection: Color { a: 0.4, ..p.blue },
    }
}

const RESIZE_HANDLE_WIDTH: f32 = 8.0;

pub fn table_view<'a, Message, F>(
    block: &'a TableBlock,
    editing_cell: Option<(usize, usize)>,
    font_size: f32,
    computed_cells: &std::collections::HashMap<(BlockId, u32, u32), acord_core::interp::Value>,
    on_msg: F,
) -> Element<'a, Message, Theme, iced_wgpu::Renderer>
where
    Message: Clone + 'a,
    F: Fn(TableMessage) -> Message + 'a + Copy,
{
    let block_id = block.id;
    let mut col_elements: Vec<Element<'a, Message, Theme, iced_wgpu::Renderer>> = Vec::new();
    let read_only = block.read_only;
    let reserve_chrome = !read_only;
    let chrome_font = font_size * 0.77;
    let corner_font = font_size * 0.69;
    let plus_font = font_size * 0.85;
    let row_h = font_size * 1.3 + CELL_PADDING.top + CELL_PADDING.bottom + 2.0;
    let header_h = chrome_font * 1.3;
    let chrome_active = !read_only
        && (block.focused_cell.is_some()
            || block.is_active
            || block.reorder_drag.is_some());
    let drag = block.reorder_drag;

    if reserve_chrome {
        let mut header_row_cells: Vec<Element<'a, Message, Theme, iced_wgpu::Renderer>> = Vec::new();
        let corner: Element<'a, Message, Theme, iced_wgpu::Renderer> = if chrome_active {
            let inner = container(
                text("\u{25A0}")
                    .size(corner_font)
                    .font(EDITOR_FONT)
            )
            .width(Length::Fixed(ROW_NUMBER_WIDTH))
            .height(Length::Fixed(header_h))
            .padding(Padding { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0 })
            .style(|_theme: &Theme| {
                let p = palette::current();
                container::Style {
                    background: None,
                    border: Border::default(),
                    text_color: Some(p.overlay0),
                    shadow: Shadow::default(),
                    snap: false,
                }
            });
            MouseArea::new(inner)
                .on_press(on_msg(TableMessage::PromoteCornerPress))
                .on_release(on_msg(TableMessage::PromoteCornerRelease))
                .into()
        } else {
            container(text(""))
                .width(Length::Fixed(ROW_NUMBER_WIDTH))
                .height(Length::Fixed(header_h))
                .into()
        };
        header_row_cells.push(corner);
        let p = palette::current();
        for (ci, w) in block.col_widths.iter().enumerate() {
            let letter = if chrome_active { column_letter(ci) } else { String::new() };
            let bg_color: Option<Color> = if let Some(ReorderDrag::Column { from, target, .. }) = drag {
                if from == ci {
                    Some(p.surface1)
                } else if target == ci && ci != from {
                    Some(Color { a: 0.4, ..p.blue })
                } else {
                    None
                }
            } else {
                None
            };
            let sort_state = block.sort_state_for(ci);
            let arrow_color = |active: bool| -> Color {
                if active { p.text } else { Color { a: 0.25, ..p.overlay0 } }
            };
            let (up_active, down_active) = match sort_state {
                Some((SortDir::Asc, _)) => (true, false),
                Some((SortDir::Desc, _)) => (false, true),
                None => (false, false),
            };
            let arrows: Element<'a, Message, Theme, iced_wgpu::Renderer> = if chrome_active {
                let up_glyph = text("\u{25B2}")
                    .size(chrome_font * 0.7)
                    .font(EDITOR_FONT)
                    .color(arrow_color(up_active));
                let down_glyph = text("\u{25BC}")
                    .size(chrome_font * 0.7)
                    .font(EDITOR_FONT)
                    .color(arrow_color(down_active));
                let stack = iced_widget::row![up_glyph, down_glyph]
                    .spacing(2.0)
                    .align_y(iced_wgpu::core::Alignment::Center);
                MouseArea::new(
                    container(stack)
                        .padding(Padding { top: 0.0, right: 4.0, bottom: 0.0, left: 4.0 })
                )
                    .on_press(on_msg(TableMessage::CycleSort(ci)))
                    .into()
            } else {
                container(text("")).width(Length::Fixed(0.0)).into()
            };

            let letter_inner: Element<'a, Message, Theme, iced_wgpu::Renderer> = iced_widget::row![
                MouseArea::new(
                    container(
                        text(letter)
                            .size(chrome_font)
                            .font(EDITOR_FONT)
                            .color(oklab::lighten_for_size(p.overlay0, chrome_font))
                    )
                    .width(Length::Fill)
                    .padding(Padding { top: 0.0, right: 0.0, bottom: 0.0, left: 6.0 })
                )
                    .on_press(on_msg(TableMessage::BeginColReorder(ci))),
                arrows,
            ]
            .spacing(0.0)
            .align_y(iced_wgpu::core::Alignment::Center)
            .into();

            let letter_container = container(letter_inner)
                .width(Length::Fixed(*w))
                .height(Length::Fixed(header_h))
                .style(move |_theme: &Theme| container::Style {
                    background: bg_color.map(Background::Color),
                    border: Border::default(),
                    text_color: None,
                    shadow: Shadow::default(),
                    snap: false,
                });
            let letter_cell: Element<'a, Message, Theme, iced_wgpu::Renderer> =
                letter_container.into();
            header_row_cells.push(letter_cell);
            header_row_cells.push(
                container(text(""))
                    .width(Length::Fixed(RESIZE_HANDLE_WIDTH))
                    .height(Length::Fixed(header_h))
                    .into()
            );
        }
        col_elements.push(iced_widget::row(header_row_cells).spacing(0.0).into());
    }

    let checkbox_col = block.checkbox_col();

    for (ri, row) in block.rows.iter().enumerate() {
        let is_header = ri == 0;
        let row_h = compute_row_height(block, ri, row, font_size, row_h);
        let mut row_cells: Vec<Element<'a, Message, Theme, iced_wgpu::Renderer>> = Vec::new();

        if reserve_chrome {
            let p = palette::current();
            let label = if chrome_active { format!("{}", ri + 1) } else { String::new() };
            let bg_color: Option<Color> = if let Some(ReorderDrag::Row { from, target, .. }) = drag {
                if from == ri {
                    Some(p.surface1)
                } else if target == ri && ri != from {
                    Some(Color { a: 0.4, ..p.blue })
                } else {
                    None
                }
            } else {
                None
            };
            let row_num_container = container(
                text(label)
                    .size(chrome_font)
                    .font(EDITOR_FONT)
                    .color(oklab::lighten_for_size(p.overlay0, chrome_font))
            )
            .width(Length::Fixed(ROW_NUMBER_WIDTH))
            .padding(Padding { top: 4.0, right: 6.0, bottom: 0.0, left: 0.0 })
            .style(move |_theme: &Theme| container::Style {
                background: bg_color.map(Background::Color),
                border: Border::default(),
                text_color: None,
                shadow: Shadow::default(),
                snap: false,
            });
            let row_num_cell: Element<'a, Message, Theme, iced_wgpu::Renderer> =
                if chrome_active && ri > 0 {
                    MouseArea::new(row_num_container)
                        .on_press(on_msg(TableMessage::BeginRowReorder(ri)))
                        .into()
                } else {
                    row_num_container.into()
                };
            row_cells.push(row_num_cell);
        }

        for (ci, cell) in row.iter().enumerate() {
            let width = block.col_widths.get(ci).copied().unwrap_or(DEFAULT_COL_WIDTH);
            let r = ri;
            let c = ci;

            let is_editing_this = editing_cell == Some((ri, ci));
                let is_focused_this = block.selection.contains(&(ri, ci))
                || block.table_selected;

            let font = if is_header {
                Font { weight: iced_wgpu::core::font::Weight::Bold, ..EDITOR_FONT }
            } else {
                EDITOR_FONT
            };

            let is_check_cell = checkbox_col && ci == 0;
            let row_is_checked = checkbox_col && !is_header && block.row_checked(ri);

            let cell_element: Element<'a, Message, Theme, iced_wgpu::Renderer> = if is_check_cell {
                let checked = if is_header { block.all_checked() } else { block.row_checked(ri) };
                let p = palette::current();
                let side = (font_size * 0.82).floor().max(8.0);
                let edge = if checked { p.green } else { p.overlay2 };
                let inner: Element<'a, Message, Theme, iced_wgpu::Renderer> = if checked {
                    container(text(" "))
                        .width(Length::Fixed(side * 0.44))
                        .height(Length::Fixed(side * 0.44))
                        .style(move |_theme: &Theme| container::Style {
                            background: Some(Background::Color(p.green)),
                            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: 2.0.into() },
                            text_color: None,
                            shadow: Shadow::default(),
                            snap: false,
                        })
                        .into()
                } else {
                    container(text(" ")).into()
                };
                let boxed = container(inner)
                    .width(Length::Fixed(side))
                    .height(Length::Fixed(side))
                    .center_x(Length::Fixed(side))
                    .center_y(Length::Fixed(side))
                    .style(move |_theme: &Theme| container::Style {
                        background: None,
                        border: Border { color: edge, width: 1.0, radius: 3.0.into() },
                        text_color: None,
                        shadow: Shadow::default(),
                        snap: false,
                    });
                let holder = container(boxed)
                    .width(Length::Fixed(width))
                    .height(Length::Fixed(row_h))
                    .center_x(Length::Fixed(width))
                    .center_y(Length::Fixed(row_h))
                    .style(move |_theme: &Theme| {
                        let ws = palette::widget_surface();
                        container::Style {
                            background: Some(Background::Color(ws.fill)),
                            border: cell_border_for(read_only),
                            text_color: None,
                            shadow: Shadow::default(),
                            snap: false,
                        }
                    });
                if read_only {
                    holder.into()
                } else {
                    let msg = if is_header {
                        TableMessage::ToggleCheckAll
                    } else {
                        TableMessage::ToggleCheck(r)
                    };
                    MouseArea::new(holder)
                        .interaction(Interaction::Pointer)
                        .on_press(on_msg(msg))
                        .into()
                }
            } else if is_editing_this
                || read_only
            {
                    let is_eval = read_only;
                let style_fn = move |_theme: &Theme, _status: text_input::Status| -> text_input::Style {
                    if is_header { header_cell_style_for(is_eval) } else { cell_input_style_for(is_eval) }
                };
                let mut input = text_input::TextInput::new("", cell)
                    .id(cell_id(block_id, ri, ci))
                    .font(font)
                    .size(font_size)
                    .padding(CELL_PADDING)
                    .width(Length::Fixed(width))
                    .style(style_fn);
                if !read_only {
                    input = input.on_input(move |val| on_msg(TableMessage::CellChanged(r, c, val)));
                }
                container(input)
                    .width(Length::Fixed(width))
                    .height(Length::Fixed(row_h))
                    .into()
            } else {
                let label_color = if is_header {
                    palette::widget_surface().header_accent
                } else if row_is_checked {
                    palette::current().overlay1
                } else {
                    palette::widget_surface().body_text
                };
                let display_text: String = if cell.trim_start().starts_with("/=") {
                    match computed_cells.get(&(block_id, ci as u32, ri as u32)) {
                        Some(v) => v.display(),
                        None => cell.clone(),
                    }
                } else {
                    cell.clone()
                };
                let display = text(display_text)
                    .size(font_size)
                    .font(font)
                    .color(oklab::lighten_for_size(label_color, font_size))
                    .wrapping(if block.wrap { Wrapping::Word } else { Wrapping::None });

                let is_eval = read_only;
                let container_style = move |_theme: &Theme| {
                    let ws = palette::widget_surface();
                    let p = palette::current();
                    let surface_fill = if is_eval { ws.eval_fill } else { ws.fill };
                    let background = if is_focused_this {
                        Some(Background::Color(Color { a: 0.45, ..p.blue }))
                    } else {
                        Some(Background::Color(surface_fill))
                    };
                    container::Style {
                        background,
                        border: cell_border_for(is_eval),
                        text_color: Some(oklab::lighten_for_size(label_color, font_size)),
                        shadow: Shadow::default(),
                        snap: false,
                    }
                };
                let cell_container = container(display)
                    .width(Length::Fixed(width))
                    .height(Length::Fixed(row_h))
                    .padding(CELL_PADDING)
                    .style(container_style);

                MouseArea::new(cell_container)
                    .on_press(on_msg(TableMessage::SelectCell(r, c)))
                    .on_double_click(on_msg(TableMessage::EditCell(r, c)))
                    .on_right_release(on_msg(TableMessage::ContextMenu(r, c)))
                    .on_enter(on_msg(TableMessage::CellEnter(r, c)))
                    .into()
            };

            row_cells.push(cell_element);

            if !read_only {
                let handle_col = ci;
                let handle: Element<'a, Message, Theme, iced_wgpu::Renderer> =
                    MouseArea::new(
                        container(text(" "))
                            .width(Length::Fixed(RESIZE_HANDLE_WIDTH))
                            .height(Length::Fixed(row_h))
                    )
                    .interaction(Interaction::ResizingHorizontally)
                    .on_press(on_msg(TableMessage::BeginColResize(handle_col)))
                    .on_double_click(on_msg(TableMessage::AutoFitCol(handle_col, font_size)))
                    .into();
                row_cells.push(handle);
            } else {
                let spacer: Element<'a, Message, Theme, iced_wgpu::Renderer> =
                    container(text(" "))
                        .width(Length::Fixed(RESIZE_HANDLE_WIDTH))
                        .height(Length::Shrink)
                        .into();
                row_cells.push(spacer);
            }
        }

        let row_el: Element<'a, Message, Theme, iced_wgpu::Renderer> =
            iced_widget::row(row_cells).spacing(0.0).into();
        col_elements.push(row_el);

        if !read_only {
            let resize_row = ri;
            let band_w: f32 = (if reserve_chrome { ROW_NUMBER_WIDTH } else { 0.0 })
                + block.col_widths.iter().sum::<f32>()
                + RESIZE_HANDLE_WIDTH * block.col_widths.len() as f32;
            let band: Element<'a, Message, Theme, iced_wgpu::Renderer> =
                MouseArea::new(
                    container(text(" "))
                        .width(Length::Fixed(band_w))
                        .height(Length::Fixed(ROW_RESIZE_HANDLE_HEIGHT))
                )
                .interaction(Interaction::ResizingVertically)
                .on_press(on_msg(TableMessage::BeginRowResize(resize_row)))
                .into();
            col_elements.push(band);
        }
    }

    let table: Element<'a, Message, Theme, iced_wgpu::Renderer> =
        iced_widget::column(col_elements).spacing(CELL_GAP_Y).into();

    let with_plus: Element<'a, Message, Theme, iced_wgpu::Renderer> = if read_only {
        table
    } else {
        let right_plus = iced_widget::button(
            text("+")
                .size(plus_font)
                .font(EDITOR_FONT)
        )
        .width(Length::Fixed(PLUS_BUTTON_THICKNESS))
        .height(Length::Fill)
        .padding(Padding { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0 })
        .style(plus_button_style)
        .on_press(on_msg(TableMessage::AddColumn));

        let table_with_right: Element<'a, Message, Theme, iced_wgpu::Renderer> =
            iced_widget::row(vec![table, right_plus.into()])
                .spacing(CELL_GAP_Y)
                .into();

        let bottom_plus = iced_widget::button(
            text("+")
                .size(plus_font)
                .font(EDITOR_FONT)
        )
        .width(Length::Fill)
        .height(Length::Fixed(PLUS_BUTTON_THICKNESS))
        .padding(Padding { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0 })
        .style(plus_button_style)
        .on_press(on_msg(TableMessage::AddRow));

        iced_widget::column(vec![table_with_right, bottom_plus.into()])
            .spacing(CELL_GAP_Y)
            .into()
    };

    let outer: Element<'a, Message, Theme, iced_wgpu::Renderer> = if read_only {
        iced_widget::container(with_plus)
            .padding(Padding { top: 6.0, right: 6.0, bottom: 6.0, left: 12.0 })
            .width(Length::Shrink)
            .style(|_theme: &Theme| {
                let ws = palette::widget_surface();
                container::Style {
                    background: Some(Background::Color(ws.eval_fill)),
                    border: Border {
                        color: ws.eval_accent,
                        width: 0.0,
                        radius: 4.0.into(),
                    },
                    text_color: None,
                    shadow: Shadow::default(),
                    snap: false,
                }
            })
            .into()
    } else {
        let wrapper = iced_widget::container(with_plus)
            .padding(Padding { top: 2.0, right: 0.0, bottom: 2.0, left: 8.0 })
            .width(Length::Shrink)
            .style(|_theme: &Theme| container::Style {
                background: None,
                border: Border::default(),
                text_color: None,
                shadow: Shadow::default(),
                snap: false,
            });

        MouseArea::new(wrapper)
            .on_move(move |pt| on_msg(TableMessage::CursorMove(pt.x, pt.y)))
            .on_release(on_msg(TableMessage::EndDrag))
            .into()
    };

    outer
}

fn fit_width(rows: &[Vec<String>], col: usize, char_w: f32) -> f32 {
    let widest = rows.iter()
        .filter_map(|r| r.get(col))
        .map(|s| s.chars().count())
        .max()
        .unwrap_or(0);
    widest as f32 * char_w + CELL_PADDING.left + CELL_PADDING.right
}

fn compute_row_height(
    block: &TableBlock,
    ri: usize,
    row: &[String],
    font_size: f32,
    default_h: f32,
) -> f32 {
    if let Some(h) = block.row_heights.get(ri).copied().flatten() {
        return h;
    }
    if !block.wrap {
        return default_h;
    }
    let line_h = font_size * 1.3;
    let char_w = font_size * 0.6;
    let pad_h = CELL_PADDING.top + CELL_PADDING.bottom + 2.0;
    let max_lines = row.iter().enumerate()
        .map(|(ci, cell)| {
            let w = block.col_widths.get(ci).copied().unwrap_or(DEFAULT_COL_WIDTH);
            let usable_w = (w - CELL_PADDING.left - CELL_PADDING.right).max(1.0);
            let chars_per_line = (usable_w / char_w).floor().max(1.0) as usize;
            // Honor explicit \n in addition to wrap-driven breaks.
            cell.lines()
                .map(|line| {
                    let n = line.chars().count().max(1);
                    (n + chars_per_line - 1) / chars_per_line
                })
                .sum::<usize>()
                .max(1)
        })
        .max()
        .unwrap_or(1);
    (max_lines as f32 * line_h + pad_h).max(default_h)
}

pub fn column_letter(mut idx: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (idx % 26) as u8) as char);
        if idx < 26 { break; }
        idx = idx / 26 - 1;
    }
    s
}

/// natural alphanumeric comparison, digit runs compared as integers.
fn compare_alphanumeric(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek(), bi.peek()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(&ca), Some(&cb)) => {
                if ca.is_ascii_digit() && cb.is_ascii_digit() {
                    let mut an = 0u64;
                    let mut bn = 0u64;
                    while let Some(&c) = ai.peek() {
                        if !c.is_ascii_digit() { break; }
                        an = an.saturating_mul(10) + (c as u64 - b'0' as u64);
                        ai.next();
                    }
                    while let Some(&c) = bi.peek() {
                        if !c.is_ascii_digit() { break; }
                        bn = bn.saturating_mul(10) + (c as u64 - b'0' as u64);
                        bi.next();
                    }
                    match an.cmp(&bn) {
                        Ordering::Equal => continue,
                        non_eq => return non_eq,
                    }
                } else {
                    let la = ca.to_ascii_lowercase();
                    let lb = cb.to_ascii_lowercase();
                    match la.cmp(&lb) {
                        Ordering::Equal => { ai.next(); bi.next(); continue; }
                        non_eq => return non_eq,
                    }
                }
            }
        }
    }
}

fn plus_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let p = palette::current();
    let ws = palette::widget_surface();
    let (bg, text_color) = match status {
        button::Status::Hovered => (Some(Background::Color(ws.fill)), p.text),
        button::Status::Pressed => (Some(Background::Color(ws.border)), p.text),
        _ => (None, p.overlay0),
    };
    button::Style {
        background: bg,
        text_color,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        shadow: Shadow::default(),
        snap: false,
    }
}

#[cfg(test)]
mod checkbox_tests {
    use super::*;

    fn rows(header: &str) -> Vec<Vec<String>> {
        vec![
            vec![header.to_string(), "part".into(), "qty".into()],
            vec!["[ ]".into(), "R_0603".into(), "12".into()],
            vec!["[x]".into(), "C_0402".into(), "30".into()],
        ]
    }

    fn table(header: &str) -> TableBlock {
        TableBlock::new(1, rows(header), 0)
    }

    #[test]
    fn every_spelling_of_a_header_bracket_declares_the_column() {
        for header in ["[]", "[ ]", "[x]", "[X]"] {
            assert!(table(header).checkbox_col(), "{header:?}");
        }
    }

    #[test]
    fn an_ordinary_header_declares_nothing() {
        for header in ["done", "", "x", "[oops]"] {
            assert!(!table(header).checkbox_col(), "{header:?}");
        }
    }

    #[test]
    fn a_row_reads_its_own_box() {
        let t = table("[ ]");
        assert!(!t.row_checked(1));
        assert!(t.row_checked(2));
    }

    #[test]
    fn toggling_a_row_flips_only_that_row() {
        let mut t = table("[ ]");
        t.handle(TableMessage::ToggleCheck(1));
        assert!(t.row_checked(1));
        assert!(t.row_checked(2));
        t.handle(TableMessage::ToggleCheck(2));
        assert!(t.row_checked(1));
        assert!(!t.row_checked(2));
    }

    #[test]
    fn the_header_never_toggles_as_a_row() {
        let mut t = table("[ ]");
        t.handle(TableMessage::ToggleCheck(0));
        assert_eq!(t.rows[0][0], "[ ]");
    }

    #[test]
    fn the_header_reads_checked_only_when_every_row_is() {
        let mut t = table("[ ]");
        assert!(!t.all_checked());
        t.handle(TableMessage::ToggleCheck(1));
        assert!(t.all_checked());
    }

    #[test]
    fn check_all_fills_every_row_then_empties_them() {
        let mut t = table("[ ]");
        t.handle(TableMessage::ToggleCheckAll);
        assert!(t.row_checked(1) && t.row_checked(2));
        assert_eq!(t.rows[0][0], "[x]");
        t.handle(TableMessage::ToggleCheckAll);
        assert!(!t.row_checked(1) && !t.row_checked(2));
        assert_eq!(t.rows[0][0], "[ ]");
    }

    #[test]
    fn a_table_without_the_header_bracket_ignores_the_messages() {
        let mut t = table("done");
        t.handle(TableMessage::ToggleCheck(1));
        t.handle(TableMessage::ToggleCheckAll);
        assert_eq!(t.rows[1][0], "[ ]");
        assert_eq!(t.rows[2][0], "[x]");
    }

    #[test]
    fn an_eval_table_is_never_toggled() {
        let mut t = TableBlock::new_eval(2, rows("[ ]"), 0);
        t.handle(TableMessage::ToggleCheck(1));
        t.handle(TableMessage::ToggleCheckAll);
        assert_eq!(t.rows[1][0], "[ ]");
        assert_eq!(t.rows[2][0], "[x]");
    }
}
