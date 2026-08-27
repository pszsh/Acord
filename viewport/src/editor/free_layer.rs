use iced_wgpu::core::mouse;
use iced_wgpu::core::{alignment, Background, Border, Element, Length, Padding, Shadow, Theme};
use iced_widget::{container, MouseArea};

use crate::block::Block as BlockTrait;
use crate::block::ViewCtx;
use crate::heading_block::HeadingBlock;
use crate::hr_block::HrBlock;
use crate::palette;
use crate::syntax;
use crate::table_block::{self, TableBlock};
use crate::text_block::TextBlock;
use crate::tree_block::TreeBlock;

use super::types::{
    FreeNodeId, FreePlacement, ImageCacheEntry, LayoutMode, Message, PromoteDragState, RenderMode,
};

impl super::EditorState {
    pub(super) fn snap_y(&self, value: f32) -> f32 {
        if !self.snapping { return value; }
        let unit = self.line_height();
        if unit <= 0.0 { return value; }
        (value / unit).round() * unit
    }

    pub(super) fn snap_x(&self, value: f32) -> f32 {
        if !self.snapping { return value; }
        let unit = self.font_size;
        if unit <= 0.0 { return value; }
        (value / unit).round() * unit
    }

    /// applies the current cursor delta to any active promote drag.
    pub fn tick_promote_drag(&mut self) -> bool {
        let (node_id, layer, origin, size, dx, dy, was_escalated) = {
            let Some(pd) = self.promote_drag.as_ref() else { return false };
            let dx = self.cursor_pos.x - pd.start_cursor.x;
            let dy = self.cursor_pos.y - pd.start_cursor.y;
            (pd.node_id.clone(), pd.layer, pd.origin, pd.size, dx, dy, pd.escalated)
        };
        let dist_sq = dx * dx + dy * dy;
        let threshold_sq = 16.0;
        if dist_sq < threshold_sq && !was_escalated {
            return false;
        }
        if !was_escalated && !self.promote_snapshot_pushed {
            self.push_undo_snapshot();
            self.redo_stack.clear();
            self.promote_snapshot_pushed = true;
        }
        if let Some(pd) = self.promote_drag.as_mut() { pd.escalated = true; }

        if self.object_mode(&node_id) == LayoutMode::Relative {
            if let FreeNodeId::Block(bid) = &node_id {
                let bid = *bid;
                self.free_placements.remove(&node_id);
                if let Some((from, to)) = self.relative_reorder_target(bid, dy) {
                    self.move_module(from, to);
                    if let Some(pd) = self.promote_drag.as_mut() {
                        pd.start_cursor = self.cursor_pos;
                        pd.reorder_target = Some(to);
                    }
                }
            }
            return true;
        }

        let placement = FreePlacement {
            layer,
            x: self.snap_x(origin.0 + dx),
            y: self.snap_y(origin.1 + dy),
            w: size.0,
            h: size.1,
        };
        self.free_placements.insert(node_id, placement);
        if self.frozen_doc_size.is_none() && self.viewport_size != (0.0, 0.0) {
            self.frozen_doc_size = Some(self.viewport_size);
        }
        true
    }

    /// applies the current cursor delta to any active resize drag.
    pub fn tick_resize_drag(&mut self) -> bool {
        let (node_id, dx, dy, start_size, axes, snapshot_pushed) = {
            let Some(rd) = self.resize_drag.as_ref() else { return false };
            let dx = self.cursor_pos.x - rd.start_cursor.x;
            let dy = self.cursor_pos.y - rd.start_cursor.y;
            (rd.node_id.clone(), dx, dy, rd.start_size, rd.axes, rd.snapshot_pushed)
        };
        let new_w = if axes.0 { self.snap_x((start_size.0 + dx).max(60.0)) } else { start_size.0 };
        let new_h = if axes.1 { self.snap_y((start_size.1 + dy).max(40.0)) } else { start_size.1 };
        let changed = self
            .free_placements
            .get(&node_id)
            .map(|p| (p.w - new_w).abs() > 0.5 || (p.h - new_h).abs() > 0.5)
            .unwrap_or(false);
        if !changed { return false; }
        if !snapshot_pushed {
            self.push_undo_snapshot();
            self.redo_stack.clear();
            if let Some(rd) = self.resize_drag.as_mut() { rd.snapshot_pushed = true; }
        }
        if let Some(p) = self.free_placements.get_mut(&node_id) {
            p.w = new_w;
            p.h = new_h;
        }
        true
    }

    /// returns the layer-0 natural size for a given free-layer node.
    pub fn natural_size_for_node(&self, node_id: &FreeNodeId) -> (f32, f32) {
        let viewport_w = if self.viewport_size.0 > 0.0 { self.viewport_size.0 } else { 800.0 };
        let default_w = viewport_w.clamp(300.0, 700.0);
        match node_id {
            FreeNodeId::Block(block_id) => {
                let module = self.module_block_ids(*block_id);
                let mut total_h: f32 = 0.0;
                let mut max_w: f32 = default_w;
                for id in &module {
                    let Some(block) = self.registry.get(id) else { continue };
                    let any = block.as_any();
                    if let Some(tab) = any.downcast_ref::<TableBlock>() {
                        let w: f32 = tab.col_widths.iter().sum::<f32>() + 60.0;
                        let h = (tab.rows.len().max(1) as f32) * (self.font_size * 1.6) + 16.0;
                        total_h += h;
                        if w > max_w { max_w = w; }
                    } else if any.is::<HeadingBlock>() {
                        total_h += self.font_size * 2.4 + 8.0;
                    } else if any.is::<HrBlock>() {
                        total_h += 24.0;
                    } else if let Some(tb) = any.downcast_ref::<TextBlock>() {
                        let lc = tb.content.line_count() as f32;
                        total_h += lc * self.font_size * 1.3 + 16.0;
                    }
                }
                (max_w, total_h.max(80.0))
            }
            FreeNodeId::Image(block_id, after_line, _src) => {
                let img = self.computed_images.iter().find(|i|
                    i.anchor.block_id == *block_id && i.anchor.after_line == *after_line
                );
                match img {
                    Some(img) => {
                        // width from the image's real aspect ratio
                        let aspect = match self.image_cache.get(&img.src) {
                            Some(ImageCacheEntry::Picture(picture)) => {
                                picture.width as f32 / picture.height.max(1) as f32
                            }
                            _ => 4.0 / 3.0,
                        };
                        (img.display_height * aspect, img.display_height)
                    }
                    None => (default_w, 200.0),
                }
            }
            _ => (default_w, 200.0),
        }
    }

    pub fn object_mode(&self, node_id: &FreeNodeId) -> LayoutMode {
        self.object_modes.get(node_id).copied().unwrap_or(self.default_object_mode)
    }

    pub(super) fn anchored_walls(&self) -> Vec<iced_wgpu::core::Rectangle> {
        self.free_placements.iter()
            .filter(|(id, _)| self.object_mode(id) == LayoutMode::Anchored)
            .map(|(_, p)| iced_wgpu::core::Rectangle {
                x: p.x,
                y: p.y,
                width: p.w,
                height: p.h,
            })
            .collect()
    }

    fn relative_reorder_target(
        &self,
        anchor: crate::selection::BlockId,
        dy: f32,
    ) -> Option<(usize, usize)> {
        let runs = self.module_runs();
        let n = runs.len();
        if n <= 1 { return None; }
        let origin = runs.iter().position(|r| r.contains(&anchor))?;
        let heights: Vec<f32> = runs.iter()
            .filter_map(|r| r.first().copied())
            .map(|a| self.module_height(a))
            .collect();
        let mut target = origin;
        if dy > 0.0 {
            let mut acc = 0.0;
            let mut i = origin + 1;
            while i < n {
                let h = heights[i];
                if dy > acc + h / 2.0 {
                    target = i;
                    acc += h;
                    i += 1;
                } else {
                    break;
                }
            }
        } else if dy < 0.0 {
            let abs = -dy;
            let mut acc = 0.0;
            let mut i = origin;
            while i > 0 {
                i -= 1;
                let h = heights[i];
                if abs > acc + h / 2.0 {
                    target = i;
                    acc += h;
                } else {
                    break;
                }
            }
        }
        if target == origin { None } else { Some((origin, target)) }
    }

    /// ensures an object has an absolute placement, creating one at the cursor.
    pub(super) fn ensure_placement_at_cursor(&mut self, node_id: FreeNodeId) {
        if self.free_placements.contains_key(&node_id) {
            self.active_free = Some(node_id);
            return;
        }
        self.push_undo_snapshot();
        self.redo_stack.clear();
        let (w, h) = self.natural_size_for_node(&node_id);
        let placement = FreePlacement {
            layer: 1,
            x: self.snap_x(self.cursor_pos.x),
            y: self.snap_y(self.cursor_pos.y),
            w,
            h,
        };
        self.free_placements.insert(node_id.clone(), placement);
        if self.frozen_doc_size.is_none() && self.viewport_size != (0.0, 0.0) {
            self.frozen_doc_size = Some(self.viewport_size);
        }
        self.active_free = Some(node_id);
    }

    /// arms a drag promotion for any free-layer node in live mode.
    pub(super) fn start_promote(&mut self, node_id: FreeNodeId, fallback_table_idx: Option<usize>) {
        if !matches!(self.render_mode, RenderMode::Live) { return; }
        // a freshly-dragged object takes the current default mode
        if !self.object_modes.contains_key(&node_id) {
            self.object_modes.insert(node_id.clone(), self.default_object_mode);
        }
        let existing = self.free_placements.get(&node_id).copied();
        let (origin, size, layer) = match existing {
            Some(p) => ((p.x, p.y), (p.w, p.h), p.layer),
            None => {
                let s = self.natural_size_for_node(&node_id);
                ((self.cursor_pos.x, self.cursor_pos.y), s, 1)
            }
        };
        self.active_free = Some(node_id.clone());
        self.promote_drag = Some(PromoteDragState {
            node_id,
            start_cursor: self.cursor_pos,
            origin,
            size,
            layer,
            escalated: false,
            fallback_table_idx,
            reorder_target: None,
        });
        self.promote_snapshot_pushed = false;
    }

    /// arms a corner-drag promotion for the table at a layout index.
    pub fn begin_promote_table_corner(&mut self, block_idx: usize) {
        let Some(&block_id) = self.layout.get(block_idx) else { return };
        self.start_promote(FreeNodeId::Block(block_id), Some(block_idx));
    }

    /// arms a drag promotion for a heading or hr block.
    pub fn begin_promote_block(&mut self, block_id: crate::selection::BlockId) {
        self.start_promote(FreeNodeId::Block(block_id), None);
    }

    /// arms a drag promotion for an inline image at a specific anchor.
    pub fn begin_promote_image(&mut self, block_id: crate::selection::BlockId, after_line: usize, src: String) {
        self.start_promote(FreeNodeId::Image(block_id, after_line, src), None);
    }

    /// wraps a block element with the promote press/release mouse area in live mode.
    pub(super) fn wrap_block_with_promote<'a>(
        &self,
        elem: Element<'a, Message, Theme, iced_wgpu::Renderer>,
        block_id: crate::selection::BlockId,
    ) -> Element<'a, Message, Theme, iced_wgpu::Renderer> {
        if !matches!(self.render_mode, RenderMode::Live) {
            return elem;
        }
        MouseArea::new(elem)
            .on_press(Message::BlockPromotePress(block_id))
            .on_release(Message::PromoteRelease)
            .on_right_release(Message::ShowObjectContextMenu { node_id: FreeNodeId::Block(block_id) })
            .into()
    }

    /// wraps an inline image element with the promote press/release mouse area in live mode.
    pub(super) fn wrap_image_with_promote<'a>(
        &self,
        elem: Element<'a, Message, Theme, iced_wgpu::Renderer>,
        block_id: crate::selection::BlockId,
        after_line: usize,
        src: String,
    ) -> Element<'a, Message, Theme, iced_wgpu::Renderer> {
        if !matches!(self.render_mode, RenderMode::Live) {
            return elem;
        }
        let node_id = FreeNodeId::Image(block_id, after_line, src.clone());
        MouseArea::new(elem)
            .on_press(Message::ImagePromotePress { block_id, after_line, src })
            .on_release(Message::PromoteRelease)
            .on_right_release(Message::ShowObjectContextMenu { node_id })
            .into()
    }

    /// builds the overlay widget for a single block at the given layout index.
    pub(super) fn build_free_block_widget(
        &self,
        block_id: crate::selection::BlockId,
    ) -> Option<Element<'_, Message, Theme, iced_wgpu::Renderer>> {
        let bi = self.layout.iter().position(|id| *id == block_id)?;
        let block = self.registry.get(&block_id)?;
        let any = block.as_any();
        if let Some(tb) = any.downcast_ref::<TextBlock>() {
            return Some(self.build_text_block_widget(tb, bi, 0, 0.0));
        }
        if let Some(tab) = any.downcast_ref::<TableBlock>() {
            let editing_cell = match self.editing.as_ref() {
                Some(path) if path.block_id == tab.id => match &path.inner {
                    crate::selection::InnerPath::Cell { row, col } => Some((*row, *col)),
                    _ => None,
                },
                _ => None,
            };
            let block_idx = bi;
            return Some(table_block::table_view(
                tab,
                editing_cell,
                self.font_size,
                &self.computed_cells,
                move |tmsg| Message::TableMsg(block_idx, tmsg),
            ));
        }
        let ctx: ViewCtx<'_, Message> = ViewCtx {
            block_index: bi,
            selection: &self.selection,
            focus: self.focus.as_ref(),
            editing: self.editing.as_ref(),
            font_size: self.font_size,
            is_dark: true,
            on_text_action: |idx, action| Message::BlockAction(idx, action),
            on_table_msg: |idx, tmsg| Message::TableMsg(idx, tmsg),
            computed_cells: &self.computed_cells,
        };
        if let Some(hb) = any.downcast_ref::<HeadingBlock>() {
            return Some(<HeadingBlock as BlockTrait<Message>>::view(hb, &ctx).base);
        }
        if let Some(hr) = any.downcast_ref::<HrBlock>() {
            return Some(<HrBlock as BlockTrait<Message>>::view(hr, &ctx).base);
        }
        if let Some(tree) = any.downcast_ref::<TreeBlock>() {
            return Some(<TreeBlock as BlockTrait<Message>>::view(tree, &ctx).base);
        }
        None
    }

    /// builds a column of overlay widgets for every block in a module.
    pub(super) fn build_free_module_widget(
        &self,
        anchor: crate::selection::BlockId,
    ) -> Option<Element<'_, Message, Theme, iced_wgpu::Renderer>> {
        let ids = self.module_block_ids(anchor);
        if ids.is_empty() { return None; }
        if ids.len() == 1 {
            return self.build_free_block_widget(ids[0]);
        }
        let parts: Vec<Element<'_, Message, Theme, iced_wgpu::Renderer>> = ids
            .iter()
            .filter_map(|id| self.build_free_block_widget(*id))
            .collect();
        if parts.is_empty() { return None; }
        Some(iced_widget::column(parts).into())
    }

    /// builds a single resize band aligned to one or two edges of a placement.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_resize_band(
        &self,
        node_id: FreeNodeId,
        horiz: bool,
        vert: bool,
        align_x: alignment::Horizontal,
        align_y: alignment::Vertical,
        zone_w: Length,
        zone_h: Length,
    ) -> Element<'_, Message, Theme, iced_wgpu::Renderer> {
        let zone = iced_widget::container(
            iced_widget::Space::new().width(Length::Fill).height(Length::Fill)
        )
        .width(zone_w)
        .height(zone_h);
        let cursor = match (horiz, vert) {
            (true, true) => mouse::Interaction::ResizingDiagonallyDown,
            (true, false) => mouse::Interaction::ResizingHorizontally,
            (false, true) => mouse::Interaction::ResizingVertically,
            (false, false) => mouse::Interaction::Idle,
        };
        let area = MouseArea::new(zone)
            .interaction(cursor)
            .on_press(Message::ResizePress { node_id, horiz, vert })
            .on_release(Message::ResizeRelease);
        iced_widget::container(area)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(align_x)
            .align_y(align_y)
            .into()
    }

    /// stacks free-placed objects at absolute positions over the editor body.
    pub(super) fn build_free_overlay(&self) -> Option<Element<'_, Message, Theme, iced_wgpu::Renderer>> {
        if self.free_placements.is_empty() {
            return None;
        }
        let mut placed: Vec<(&FreeNodeId, &FreePlacement)> = self.free_placements.iter().collect();
        placed.sort_by_key(|(_, pl)| pl.layer);

        let mut layers: Vec<Element<'_, Message, Theme, iced_wgpu::Renderer>> = Vec::new();
        for &(id, placement) in &placed {
            let inner_opt: Option<Element<'_, Message, Theme, iced_wgpu::Renderer>> = match id {
                FreeNodeId::Table(block_id, after_line) => self
                    .computed_tables
                    .iter()
                    .find(|ct| ct.anchor.block_id == *block_id && ct.anchor.after_line == *after_line)
                    .map(|ct| self.build_computed_table_widget(ct)),
                FreeNodeId::Block(block_id) => self
                    .build_free_module_widget(*block_id)
                    .map(|el| self.wrap_block_with_promote(el, *block_id)),
                FreeNodeId::Image(block_id, after_line, src) => self
                    .computed_images
                    .iter()
                    .find(|img| img.anchor.block_id == *block_id
                        && img.anchor.after_line == *after_line
                        && img.src == *src)
                    .map(|img| {
                        let inner: Element<'_, Message, Theme, iced_wgpu::Renderer> =
                            if let Some(prose) = &img.prose {
                                iced_widget::text(prose.clone())
                                    .font(syntax::EDITOR_FONT)
                                    .size(self.font_size)
                                    .color(palette::current().text)
                                    .into()
                            } else if let Some(ImageCacheEntry::Picture(picture)) = self.image_cache.get(&img.src) {
                                iced_widget::image(picture.handle.clone())
                                    .width(Length::Fill)
                                    .height(Length::Fill)
                                    .into()
                            } else {
                                let p = palette::current();
                                iced_widget::text(format!("[image: {}]", img.alt))
                                    .font(syntax::EDITOR_FONT)
                                    .size(self.font_size)
                                    .color(p.overlay0)
                                    .into()
                            };
                        self.wrap_image_with_promote(
                            inner,
                            img.anchor.block_id,
                            img.anchor.after_line,
                            img.src.clone(),
                        )
                    }),
                FreeNodeId::Tree(_, _) => None,
            };
            let Some(inner) = inner_opt else { continue };

            let is_active = self.active_free.as_ref() == Some(id);
            let band = (self.font_size * 1.3).max(18.0);
            let body: Element<'_, Message, Theme, iced_wgpu::Renderer> = if is_active {
                let right = self.build_resize_band(
                    id.clone(),
                    true, false,
                    alignment::Horizontal::Right, alignment::Vertical::Top,
                    Length::Fixed(band), Length::Fixed((placement.h - band).max(0.0)),
                );
                let bottom = self.build_resize_band(
                    id.clone(),
                    false, true,
                    alignment::Horizontal::Left, alignment::Vertical::Bottom,
                    Length::Fixed((placement.w - band).max(0.0)), Length::Fixed(band),
                );
                let corner = self.build_resize_band(
                    id.clone(),
                    true, true,
                    alignment::Horizontal::Right, alignment::Vertical::Bottom,
                    Length::Fixed(band), Length::Fixed(band),
                );
                iced_widget::stack![iced_widget::scrollable(inner), right, bottom, corner].into()
            } else {
                iced_widget::scrollable(inner).into()
            };
            let sized = iced_widget::container(body)
                .width(Length::Fixed(placement.w))
                .height(Length::Fixed(placement.h))
                .style(move |_theme: &Theme| {
                    let p = palette::current();
                    let (border_color, border_w) = if is_active {
                        (p.blue, 2.0)
                    } else {
                        (p.surface1, 1.0)
                    };
                    container::Style {
                        background: Some(Background::Color(p.base)),
                        border: Border { color: border_color, width: border_w, radius: 4.0.into() },
                        text_color: None,
                        shadow: Shadow::default(),
                        snap: false,
                    }
                });

            let positioned = iced_widget::container(sized)
                .padding(Padding { top: placement.y, right: 0.0, bottom: 0.0, left: placement.x })
                .width(Length::Fill)
                .height(Length::Fill);
            layers.push(positioned.into());
        }

        if layers.is_empty() {
            None
        } else {
            Some(iced_widget::stack(layers).into())
        }
    }
}
