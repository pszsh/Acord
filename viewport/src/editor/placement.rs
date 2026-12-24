use std::collections::HashMap;
use std::time::Instant;

use iced_runtime::user_interface::UserInterface;
use iced_wgpu::core::mouse::ScrollDelta;
use iced_wgpu::core::widget::operation::scrollable::{scroll_to, AbsoluteOffset};
use iced_wgpu::core::widget::operation::{Operation, Scrollable};
use iced_wgpu::core::widget::Id as WidgetId;
use iced_wgpu::core::{Rectangle, Theme, Vector};

use crate::scroll::{self, DocMap, LineSpan, Wheel};
use crate::selection::BlockId;
use crate::text_widget::{Cursor, Geometry, Position};

use super::{block_editor_id, block_frame_id, RenderMode};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Row {
    Third,
    At(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Placement {
    Offset(f32),
    Line { line: usize, at: Row },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Pin {
    line: usize,
    y: f32,
}

#[derive(Debug, Default)]
pub struct Viewing {
    pub(super) map: DocMap,
    wheel: Wheel,
    pub(super) placement: Option<Placement>,
    pin: Option<Pin>,
    scrolled: bool,
    settled: f32,
}

pub struct Outline {
    scroll_id: WidgetId,
    blocks: Vec<(BlockId, usize)>,
    cursor_line: Option<usize>,
    line_h: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CursorPlace {
    caret: Position,
    anchor: Option<Position>,
    y: Option<f32>,
}

impl CursorPlace {
    pub(super) fn moved(self, to: impl Fn(Position) -> Position) -> CursorPlace {
        CursorPlace { caret: to(self.caret), anchor: self.anchor.map(&to), y: self.y }
    }
}

#[derive(Default)]
struct Survey {
    scroll: Option<(Rectangle, Rectangle, f32)>,
    texts: HashMap<BlockId, (Rectangle, Geometry)>,
    frames: HashMap<BlockId, Rectangle>,
}

struct Surveying<'a> {
    scroll_id: &'a WidgetId,
    blocks: HashMap<WidgetId, BlockId>,
    found: Survey,
}

impl Operation for Surveying<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&WidgetId>, bounds: Rectangle) {
        if let Some(block) = id.and_then(|id| self.blocks.get(id)) {
            self.found.frames.insert(*block, bounds);
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&WidgetId>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        if id == Some(self.scroll_id) {
            self.found.scroll = Some((bounds, content_bounds, translation.y));
        }
    }

    fn custom(&mut self, id: Option<&WidgetId>, bounds: Rectangle, state: &mut dyn std::any::Any) {
        if let (Some(block), Some(geometry)) = (id.and_then(|id| self.blocks.get(id)), state.downcast_ref::<Geometry>()) {
            self.found.texts.insert(*block, (bounds, geometry.clone()));
        }
    }
}

struct Requesting<'a> {
    target: &'a WidgetId,
    offset: f32,
}

impl Operation for Requesting<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn custom(&mut self, id: Option<&WidgetId>, _bounds: Rectangle, state: &mut dyn std::any::Any) {
        if id == Some(self.target)
            && let Some(geometry) = state.downcast_mut::<Geometry>()
        {
            geometry.requested = Some(self.offset);
        }
    }
}

enum Owner {
    Scrollable,
    Editor(WidgetId),
}

impl Viewing {
    pub fn settle<M>(
        &mut self,
        outline: &Outline,
        ui: &mut UserInterface<'_, M, Theme, iced_wgpu::Renderer>,
        renderer: &iced_wgpu::Renderer,
    ) -> bool {
        let Some((map, owner)) = outline.map_of(&outline.survey(ui, renderer)) else {
            self.map = DocMap::default();
            return false;
        };
        let scrolled = self.scrolled || (matches!(owner, Owner::Scrollable) && (map.offset - self.settled).abs() > 0.5);
        self.scrolled = false;
        let target = match self.placement.take() {
            Some(Placement::Offset(offset)) => {
                self.pin = None;
                Some(map.clamp(offset))
            }
            Some(Placement::Line { line, at }) => {
                let y = match at {
                    Row::Third => map.third_y(),
                    Row::At(y) => y,
                };
                let offset = map.reveal(line, y);
                self.pin = offset.and_then(|offset| map.lines.get(line).map(|span| Pin { line, y: span.top - offset }));
                offset
            }
            None => self.hold(&map, outline.cursor_line, scrolled),
        };
        let target = match owner {
            Owner::Scrollable => target.map(f32::round),
            Owner::Editor(_) => target,
        };
        let moves = target.filter(|target| (target - map.offset).abs() > 0.5);
        let offset = moves.unwrap_or(map.offset);
        self.settled = offset;
        self.map = DocMap { offset, ..map };
        if moves.is_none() {
            return false;
        }
        match owner {
            Owner::Scrollable => {
                ui.operate(renderer, &mut scroll_to::<()>(outline.scroll_id.clone(), AbsoluteOffset { x: None, y: Some(offset) }));
                false
            }
            Owner::Editor(id) => {
                ui.operate(renderer, &mut Requesting { target: &id, offset });
                true
            }
        }
    }

    fn hold(&mut self, map: &DocMap, cursor_line: Option<usize>, scrolled: bool) -> Option<f32> {
        let Some(line) = cursor_line else {
            self.pin = None;
            return None;
        };
        match self.pin {
            Some(pin) if pin.line == line && !scrolled && map.shows_whole(line, pin.y) => map.reveal(line, pin.y),
            _ => {
                self.pin = map.screen_y(line).filter(|y| map.shows_whole(line, *y)).map(|y| Pin { line, y });
                None
            }
        }
    }

    pub(super) fn turn(&mut self, notches: f32, ranks: &[scroll::Rung], at: Instant) {
        let Some(step) = self.wheel.turn(notches, at) else { return };
        let offset = self.map.stepped(step, ranks);
        self.map.offset = offset;
        self.placement = Some(Placement::Offset(offset));
        self.scrolled = true;
    }

    pub(super) fn mark_scrolled(&mut self) {
        self.scrolled = true;
    }
}

impl Outline {
    fn survey<M>(&self, ui: &mut UserInterface<'_, M, Theme, iced_wgpu::Renderer>, renderer: &iced_wgpu::Renderer) -> Survey {
        let blocks: HashMap<WidgetId, BlockId> = self
            .blocks
            .iter()
            .flat_map(|(id, _)| [(block_editor_id(*id), *id), (block_frame_id(*id), *id)])
            .collect();
        let mut surveying = Surveying { scroll_id: &self.scroll_id, blocks, found: Survey::default() };
        ui.operate(renderer, &mut surveying);
        surveying.found
    }

    fn map_of(&self, survey: &Survey) -> Option<(DocMap, Owner)> {
        let inset = super::TITLE_BAR_H;
        let line_h = self.line_h;
        if let Some((bounds, content, offset)) = survey.scroll {
            let mut lines: Vec<LineSpan> = Vec::new();
            for (id, line_count) in &self.blocks {
                let floor = lines.last().map_or(0.0, |span| span.top + span.height);
                let spans: Vec<LineSpan> = match (survey.texts.get(id), survey.frames.get(id)) {
                    (Some((at, geometry)), _) => geometry
                        .lines
                        .iter()
                        .map(|span| LineSpan { top: at.y - content.y + span.top, height: span.height })
                        .collect(),
                    (None, Some(at)) => (0..*line_count)
                        .map(|k| LineSpan { top: at.y - content.y, height: if k == 0 { at.height } else { 0.0 } })
                        .collect(),
                    (None, None) => vec![LineSpan { top: floor, height: 0.0 }; *line_count],
                };
                lines.extend(spans.into_iter().take(*line_count));
            }
            let max = (content.height - bounds.height).max(0.0);
            return Some((DocMap { lines, offset, view: bounds.height, inset, max, line_h }, Owner::Scrollable));
        }
        let (id, (_, geometry)) = survey.texts.iter().find(|(_, (_, geometry))| geometry.scrolls)?;
        let map = DocMap {
            lines: geometry.lines.clone(),
            offset: geometry.offset,
            view: geometry.view,
            inset,
            max: geometry.max,
            line_h,
        };
        Some((map, Owner::Editor(block_editor_id(*id))))
    }
}

impl super::EditorState {
    pub fn outline(&self) -> Outline {
        Outline {
            scroll_id: WidgetId::from(self.ids.scroll.clone()),
            blocks: self.iter_blocks().map(|block| (block.id(), block.line_count())).collect(),
            cursor_line: self.cursor_global_line(),
            line_h: self.line_height(),
        }
    }

    pub fn take_viewing(&mut self) -> Viewing {
        std::mem::take(&mut self.viewing)
    }

    pub fn put_viewing(&mut self, viewing: Viewing) {
        self.viewing = viewing;
    }

    pub(super) fn cursor_global_line(&self) -> Option<usize> {
        let block = self.block_at(self.focused_block)?;
        self.text_block_at(self.focused_block)?;
        Some(block.start_line() + self.content().cursor().position.line)
    }

    pub(super) fn turn_wheel(&mut self, delta: ScrollDelta, at: Instant) {
        let notches = scroll::notches(delta, self.line_height());
        let ranks = scroll::rank_lines(&self.full_text());
        self.viewing.turn(notches, &ranks, at);
    }

    pub(super) fn cursor_place(&self) -> Option<CursorPlace> {
        let block = self.block_at(self.focused_block)?;
        self.text_block_at(self.focused_block)?;
        let start = block.start_line();
        let cursor = self.content().cursor();
        let global = |p: Position| Position { line: start + p.line, column: p.column };
        let caret = global(cursor.position);
        Some(CursorPlace { caret, anchor: cursor.selection.map(global), y: self.viewing.map.screen_y(caret.line) })
    }

    pub(super) fn cursor_ends(&self) -> Option<(Position, Position)> {
        let place = self.cursor_place()?;
        Some((place.anchor.unwrap_or(place.caret), place.caret))
    }

    pub(super) fn restore_place(&mut self, place: CursorPlace) {
        self.select_global(place.anchor.unwrap_or(place.caret), place.caret, self.render_mode == RenderMode::Live);
        if let Some(y) = place.y {
            self.viewing.placement = Some(Placement::Line { line: place.caret.line, at: Row::At(y) });
        }
    }

    pub(super) fn keep_place(&mut self, place: Option<CursorPlace>) {
        if let Some(place) = place {
            self.restore_place(place);
        }
    }

    pub(super) fn focus_cursor_block(&mut self) {
        if self.render_mode != RenderMode::View
            && let Some(tb) = self.text_block_at(self.focused_block)
        {
            self.pending_focus = Some(block_editor_id(tb.id));
        }
    }

    pub(super) fn select_global(&mut self, from: Position, to: Position, open_headings: bool) {
        let Some(mut idx) = self.block_index_at_line(to.line) else { return };
        if self.text_block_at(idx).is_none() && open_headings {
            if let Some(heading) = self.block_at(idx).filter(|b| b.as_any().is::<crate::heading_block::HeadingBlock>()).map(|b| b.id()) {
                self.open_heading(heading);
            }
            let Some(opened) = self.block_index_at_line(to.line) else { return };
            idx = opened;
        }
        let Some(start) = self.text_block_at(idx).map(|_| self.block_at(idx).map_or(0, |b| b.start_line())) else { return };
        if idx != self.focused_block {
            self.set_focused_block(idx);
        }
        let local = |p: Position| Position { line: p.line.saturating_sub(start), column: p.column };
        let selection = (from != to).then(|| local(from));
        self.safe_move_to(Cursor { position: local(to), selection });
    }
}

#[cfg(test)]
mod feel {
    use std::time::{Duration, Instant};

    use iced_runtime::user_interface::{Cache, UserInterface};
    use iced_wgpu::core::mouse::ScrollDelta;
    use iced_wgpu::core::{Pixels, Size};

    use crate::editor::{EditorState, Message, RenderMode};
    use crate::text_widget::{Action, Edit};

    const SIZE: Size = Size::new(900.0, 638.0);

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        match got == wanted {
            true => Ok(()),
            false => Err(format!("{what}: got {got:?}, wanted {wanted:?}")),
        }
    }

    fn hundredths(y: f32) -> i64 {
        (y * 100.0).round() as i64
    }

    fn rows(count: usize) -> String {
        (0..count).map(|i| format!("row {i:03} words")).collect::<Vec<_>>().join("\n")
    }

    fn sections(count: usize) -> String {
        format!("# One\nalpha\n\n# Two\n{}\n", rows(count))
    }

    fn renderer() -> iced_wgpu::Renderer {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("the machine has a graphics adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("the adapter gives a device");
        let engine = iced_wgpu::Engine::new(
            &adapter,
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            None,
            iced_graphics::Shell::headless(),
        );
        crate::fonts::install();
        iced_wgpu::Renderer::new(engine, crate::fonts::TEXT_FONT, Pixels(14.0))
    }

    struct Window {
        ed: EditorState,
        renderer: iced_wgpu::Renderer,
        cache: Option<Cache>,
    }

    impl Window {
        fn open(source: &str, mode: RenderMode) -> Window {
            let mut ed = EditorState::new();
            ed.viewport_size = (SIZE.width, SIZE.height);
            ed.load_doc(source, None);
            ed.update(Message::SetRenderMode(mode));
            let mut window = Window { ed, renderer: renderer(), cache: None };
            window.frames(3);
            window
        }

        fn frame(&mut self) {
            let outline = self.ed.outline();
            let mut viewing = self.ed.take_viewing();
            let cache = self.cache.take().unwrap_or_default();
            let mut ui = UserInterface::build(self.ed.view(), SIZE, cache, &mut self.renderer);
            if viewing.settle(&outline, &mut ui, &self.renderer) {
                ui = ui.relayout(SIZE, &mut self.renderer);
            }
            self.cache = Some(ui.into_cache());
            self.ed.put_viewing(viewing);
        }

        fn frames(&mut self, count: usize) {
            for _ in 0..count {
                self.frame();
            }
        }

        fn send(&mut self, message: Message) {
            self.ed.update(message);
            self.frames(3);
        }

        fn line_y(&self, line: usize) -> Option<i64> {
            self.ed.viewing.map.screen_y(line).map(hundredths)
        }

        fn row(&self, line: usize) -> Option<usize> {
            let map = &self.ed.viewing.map;
            map.screen_y(line).map(|y| ((y - map.inset) / map.line_h).round() as usize + 1)
        }

        fn third_row(&self) -> usize {
            self.ed.viewing.map.rows().div_ceil(3)
        }

        fn cursor_line_and_y(&self) -> (Option<usize>, Option<i64>) {
            let line = self.ed.cursor_global_line();
            (line, line.and_then(|line| self.line_y(line)))
        }

        fn selected(&self) -> Option<String> {
            self.ed.content().selection()
        }
    }

    #[test]
    fn a_found_line_comes_to_the_top_third_in_every_mode() {
        let mut editor = Window::open(&rows(200), RenderMode::Editor);
        editor.send(Message::FindQueryChanged("row 120".into()));
        is(editor.row(120), Some(editor.third_row()), "Editor mode, the match on line 120 of 200")
            .expect("the matched line sits on the row a third of the way down");

        let mut live = Window::open(&sections(200), RenderMode::Live);
        live.send(Message::FindQueryChanged("row 150".into()));
        is(live.row(154), Some(live.third_row()), "Live mode, the match on global line 154, below two headings")
            .expect("in a document of several blocks the matched line comes to the same row");
    }

    #[test]
    fn a_found_line_near_the_end_rises_only_as_far_as_the_document_allows() {
        let mut editor = Window::open(&rows(200), RenderMode::Editor);
        editor.send(Message::FindQueryChanged("row 198".into()));
        let map = &editor.ed.viewing.map;
        let at_end = ((map.lines[198].top - map.max - map.inset) / map.line_h).round() as usize + 1;
        is(editor.row(198), Some(at_end), "the match on line 198 of 200")
        .expect("the document scrolls to its end and the line sits as high as that puts it");
        is(at_end > editor.third_row(), true, "the row line 198 lands on")
            .expect("at the end the line cannot reach the top third, which is what makes this the other case");
    }

    #[test]
    fn find_in_live_selects_the_match_inside_the_block_that_holds_it() {
        let mut live = Window::open(&sections(60), RenderMode::Live);
        live.send(Message::FindQueryChanged("row 040".into()));
        is((live.ed.cursor_global_line(), live.selected()), (Some(44), Some("row 040".to_string())), "Live mode, finding row 040")
            .expect("the cursor moves into the block holding the match and selects it");

        live.send(Message::FindNext);
        is(live.selected(), Some("row 040".to_string()), "Next with one match")
            .expect("Next with a single match lands on it again");
    }

    #[test]
    fn view_mode_goes_to_matches_and_never_replaces_them() {
        let mut view = Window::open(&sections(60), RenderMode::View);
        view.send(Message::FindQueryChanged("row 03".into()));
        view.send(Message::FindNext);
        is(view.selected(), Some("row 03".to_string()), "View mode, the second match for row 03")
            .expect("View mode moves to and selects each match");
        is(view.ed.cursor_global_line(), Some(35), "the second of ten matches, row 031")
            .expect("Next moves on to the second match");

        view.send(Message::ReplaceQueryChanged("gone".into()));
        view.send(Message::ReplaceAll);
        is(view.ed.get_clean_text(), sections(60), "Replace All in View mode")
            .expect("View mode replaces nothing");
    }

    #[test]
    fn live_mode_replaces_a_match_and_moves_to_the_next() {
        let mut live = Window::open(&sections(60), RenderMode::Live);
        live.send(Message::FindQueryChanged("row 041".into()));
        live.send(Message::ReplaceQueryChanged("ROW".into()));
        live.send(Message::ReplaceOne);
        is(
            live.ed.get_clean_text().lines().nth(45).map(str::to_string),
            Some("ROW words".to_string()),
            "Replace on the one match for row 041",
        )
        .expect("Live mode replaces the match in its block");
    }

    #[test]
    fn quoting_a_line_keeps_the_cursor_and_the_line_where_they_were() {
        let mut editor = Window::open(&rows(200), RenderMode::Editor);
        editor.send(Message::FindQueryChanged("row 100".into()));
        let before = editor.cursor_line_and_y();
        editor.send(Message::ToggleBlockquote);
        is(editor.cursor_line_and_y(), before, "Editor mode, quoting line 100 after finding it")
            .expect("the cursor stays on the quoted line and the line stays where it was on screen");
        is(editor.ed.get_clean_text().lines().nth(100).map(str::to_string), Some("> row 100 words".to_string()), "line 100")
            .expect("the line is quoted");
    }

    #[test]
    fn replacing_every_match_keeps_the_cursor_and_its_line() {
        let mut editor = Window::open(&rows(200), RenderMode::Editor);
        editor.send(Message::FindQueryChanged("row 10".into()));
        let before = editor.cursor_line_and_y();
        editor.send(Message::ReplaceQueryChanged("ROW 10".into()));
        editor.send(Message::ReplaceAll);
        is(editor.cursor_line_and_y(), before, "Editor mode, replacing all ten matches for row 10 while on the first")
            .expect("the cursor stays on its line and the line stays where it was");
        is(editor.ed.get_clean_text().lines().nth(109).map(str::to_string), Some("ROW 109 words".to_string()), "line 109")
            .expect("every match is replaced");
    }

    #[test]
    fn undoing_an_edit_keeps_its_line_where_it_was() {
        let mut editor = Window::open(&rows(200), RenderMode::Editor);
        editor.send(Message::FindQueryChanged("row 100".into()));
        editor.send(Message::EditorAction(Action::Edit(Edit::Insert('x'))));
        let before = editor.cursor_line_and_y();
        editor.send(Message::Undo);
        is(editor.cursor_line_and_y(), before, "Editor mode, typing over a match on line 100 and undoing it")
            .expect("the undone line keeps its place on screen");
    }

    #[test]
    fn switching_modes_keeps_the_cursor_and_its_line() {
        let mut window = Window::open(&sections(120), RenderMode::Live);
        window.send(Message::FindQueryChanged("row 090".into()));
        let before = (window.ed.cursor_place().map(|place| place.caret), window.cursor_line_and_y().1);
        let place = || (Some(crate::text_widget::Position { line: 94, column: 7 }), before.1);
        is(before, place(), "Live mode after finding row 090").expect("the cursor sits at the end of the match");

        for mode in [RenderMode::Editor, RenderMode::View, RenderMode::Live] {
            window.send(Message::SetRenderMode(mode));
            is(
                (window.ed.cursor_place().map(|place| place.caret), window.cursor_line_and_y().1),
                place(),
                &format!("after switching to {mode:?}"),
            )
            .expect("the cursor stays where it was and its line stays at the same height");
        }
    }

    #[test]
    fn a_slow_notch_moves_one_line_and_a_fast_turn_settles_on_a_paragraph() {
        let paragraphs: String = (0..20).map(|p| rows(5).replace("row", &format!("p{p:02}"))).collect::<Vec<_>>().join("\n\n");
        let mut editor = Window::open(&paragraphs, RenderMode::Editor);
        let line_h = editor.ed.line_height();
        let start = Instant::now();
        editor.ed.turn_wheel(ScrollDelta::Lines { x: 0.0, y: -1.0 }, start);
        editor.frames(3);
        is(hundredths(editor.ed.viewing.map.offset), hundredths(line_h), "one notch down")
            .expect("a single notch moves the document one line");

        for i in 0..12 {
            editor.ed.turn_wheel(ScrollDelta::Lines { x: 0.0, y: -1.0 }, start + Duration::from_millis(400 + i * 20));
        }
        editor.frames(3);
        let map = &editor.ed.viewing.map;
        is(hundredths(map.offset), hundredths(map.lines[12].top - map.inset), "twelve more notches, 20 ms apart")
            .expect("seven line steps, a two-line stride and a three-line stride put the third paragraph's first line at the top");
    }
}
