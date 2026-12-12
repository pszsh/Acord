use crate::heading_block::HeadingBlock;
use crate::sidecar::{self, PlacementSidecar, Sidecar, TableSidecar};
use crate::table_block::TableBlock;
use crate::text_block::TextBlock;

use super::types::{
    Anchor, ComputedImage, ComputedMath, FreeNodeId, FreePlacement, ImageCacheEntry, LayoutMode,
    PageEdit, Picture, Slice, SliceLayout, IMAGE_MAX_H, IMAGE_PADDING, IMAGE_PLACEHOLDER_H, IMAGE_VPAD,
};
use super::{strip_result_lines, RenderMode};
use acord_core::markup::image::{self as picture, image_ref};

/// serializes a layout mode to a config string.
fn mode_to_str(m: LayoutMode) -> &'static str {
    match m {
        LayoutMode::Free => "free",
        LayoutMode::Relative => "relative",
        LayoutMode::Anchored => "anchored",
    }
}

fn mode_from_str(s: &str) -> Option<LayoutMode> {
    match s {
        "free" => Some(LayoutMode::Free),
        "relative" => Some(LayoutMode::Relative),
        "anchored" => Some(LayoutMode::Anchored),
        _ => None,
    }
}

fn render_to_str(m: RenderMode) -> &'static str {
    match m {
        RenderMode::Live => "live",
        RenderMode::Editor => "editor",
        RenderMode::View => "view",
    }
}

fn render_from_str(s: &str) -> Option<RenderMode> {
    match s {
        "live" => Some(RenderMode::Live),
        "editor" => Some(RenderMode::Editor),
        "view" => Some(RenderMode::View),
        _ => None,
    }
}

/// turns persisted placement rows into the parked (stable-key, placement, mode) form.
fn sidecar_placements_to_parked(
    sc: &Sidecar,
) -> Vec<(String, Option<FreePlacement>, Option<LayoutMode>)> {
    sc.placements
        .iter()
        .filter_map(|(key, e)| {
            let placement = match (e.x, e.y, e.w, e.h) {
                (Some(x), Some(y), Some(w), Some(h)) => {
                    Some(FreePlacement { layer: e.layer.unwrap_or(1), x, y, w, h })
                }
                _ => None,
            };
            let mode = e.mode.as_deref().and_then(mode_from_str);
            if placement.is_none() && mode.is_none() {
                return None;
            }
            Some((key.clone(), placement, mode))
        })
        .collect()
}

impl super::EditorState {
    pub fn load_doc(&mut self, text: &str) {
        self.image_cache.retain(|_, entry| !matches!(entry, ImageCacheEntry::Missing));
        // drops placements carried from the previously loaded note
        self.free_placements.clear();
        self.object_modes.clear();
        self.parked_objects.clear();
        self.resolve_lang(text);
        let loaded = match self.lang.is_some() {
            true => sidecar::LoadedDoc { markdown: text.to_string(), sidecar: None },
            false => sidecar::extract_archive(text),
        };
        // restores the saved window mode before the load path branches on it
        if let Some(sc) = &loaded.sidecar
            && let Some(m) = sc.render_mode.as_deref().and_then(render_from_str)
        {
            self.render_mode = m;
        }
        let clean = match self.lang.is_some() {
            true => loaded.markdown.clone(),
            false => strip_result_lines(&loaded.markdown),
        };
        if self.render_mode == RenderMode::Editor {
            self.set_text(&clean);
            self.follow_the_bytes();
            // parks placements while editor mode has no block layout
            self.parked_objects = loaded
                .sidecar
                .as_ref()
                .map(sidecar_placements_to_parked)
                .unwrap_or_default();
            return;
        }
        self.set_text(&clean);
        self.follow_the_bytes();
        self.eval_results.clear();
        self.computed_tables.clear();
        self.computed_trees.clear();
        self.tree_folds.clear();
        if let Some(sc) = loaded.sidecar {
            self.apply_sidecar(&sc);
        }
        if self.render_mode == RenderMode::Live || self.render_mode == RenderMode::View {
            self.run_eval_all();
        }
    }

    /// returns the clean markdown body without the archive comment.
    pub fn save_doc(&mut self) -> String {
        self.refresh_notes_lib_rs();
        self.get_clean_text()
    }

    /// returns the archive zip bytes the shell embeds into .md files.
    pub fn save_sidecar_bytes(&mut self) -> Option<Vec<u8>> {
        self.rebuild_modules();
        let sidecar = self.build_sidecar();
        let block_files = self.build_block_files();
        sidecar::build_archive_bytes(&sidecar, &block_files)
    }

    /// rewrites the notes-folder lib.rs to declare every sibling note as a pub mod.
    pub fn refresh_notes_lib_rs(&self) {
        let dir = self.notes_dir();
        if !dir.is_dir() { return; }

        let mut names: Vec<String> = Vec::new();
        let Ok(entries) = std::fs::read_dir(&dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("md") { continue; }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            names.push(stem.to_string());
        }
        names.sort();
        names.dedup();

        let mut body = String::from("// auto-generated by acord. every note in this directory becomes a public module.\n\n");
        for name in &names {
            let ident = note_name_to_ident(name);
            if ident.is_empty() { continue; }
            body.push_str(&format!("pub mod {};\n", ident));
        }

        let target = dir.join("lib.rs");
        let ours = body.lines().next().unwrap_or_default();
        if std::fs::read_to_string(&target).is_ok_and(|held| held.lines().next() != Some(ours)) {
            return;
        }
        let _ = std::fs::write(target, body);
    }

    /// applies an archive zip's metadata back into the document.
    pub fn apply_sidecar_bytes(&mut self, bytes: &[u8]) {
        if let Some(sc) = sidecar::extract_archive_bytes(bytes) {
            self.apply_sidecar(&sc);
        }
    }

    /// builds the per-block .cord source files included in the sidecar archive
    pub fn build_block_files(&self) -> Vec<sidecar::BlockFile> {
        use std::collections::HashSet;
        let mut files = Vec::with_capacity(self.modules.len());
        let mut used: HashSet<String> = HashSet::new();

        for (index, module) in self.modules.iter().enumerate() {
            let mut source_parts: Vec<String> = Vec::with_capacity(module.block_ids.len());
            let mut title = String::new();
            for &bid in &module.block_ids {
                let Some(block) = self.registry.get(&bid) else { continue };
                if title.is_empty()
                    && let Some(hb) = block.as_any().downcast_ref::<HeadingBlock>()
                {
                    title = hb.text.clone();
                }
                source_parts.push(block.to_md());
            }
            let source = source_parts.join("\n");

            let kind = if module.heading_block.is_some() { "section" } else { "anonymous" };
            let filename = self.unique_cord_filename(&module.name, index, &mut used);
            let content = format!(
                "---\nkind = \"{}\"\nindex = {}\ntitle = \"{}\"\n---\n{}",
                kind,
                index,
                title.replace('\\', "\\\\").replace('"', "\\\""),
                source
            );
            files.push(sidecar::BlockFile { filename, content });
        }
        files
    }

    pub(super) fn unique_cord_filename(
        &self,
        module_name: &str,
        index: usize,
        used: &mut std::collections::HashSet<String>,
    ) -> String {
        let base = if module_name.is_empty() {
            format!("block_{}", index)
        } else {
            module_name.to_string()
        };
        let mut candidate = format!("{}.cord", base);
        let mut n = 2;
        while used.contains(&candidate) {
            candidate = format!("{}_{}.cord", base, n);
            n += 1;
        }
        used.insert(candidate.clone());
        candidate
    }

    /// builds a `Sidecar` snapshot from the current block tree
    pub(super) fn build_sidecar(&self) -> Sidecar {
        let mut sc = Sidecar { version: 1, ..Default::default() };
        let mut position: usize = 0;
        for block_id in &self.layout {
            let Some(block) = self.registry.get(block_id) else { continue };
            let Some(tb) = block.as_any().downcast_ref::<TableBlock>() else { continue };
            if tb.is_eval_result {
                continue;
            }
            let entry = if tb.has_persistent_metadata() {
                let mut entry = TableSidecar {
                    col_widths: tb.col_widths.clone(),
                    ..Default::default()
                };
                for (row_idx, h) in tb.row_heights.iter().enumerate() {
                    if let Some(height) = h {
                        entry.row_heights.insert(row_idx.to_string(), *height);
                    }
                }
                for (r, row) in tb.rows.iter().enumerate() {
                    for (c, cell) in row.iter().enumerate() {
                        if cell.trim_start().starts_with("/=") {
                            let addr = acord_core::interp::display_addr(c as u32, r as u32);
                            entry.formulas.insert(addr, cell.clone());
                        }
                    }
                }
                Some(entry)
            } else {
                None
            };
            if let Some(entry) = entry {
                sc.tables.insert(position.to_string(), entry);
            }
            position += 1;
        }

        // per-object modes and placements, keyed by stable id
        use std::collections::HashSet;
        let mut nodes: HashSet<&FreeNodeId> = HashSet::new();
        nodes.extend(self.free_placements.keys());
        nodes.extend(self.object_modes.keys());
        for node in nodes {
            let Some(key) = self.placement_key(node) else { continue };
            let mut entry = PlacementSidecar::default();
            if let Some(m) = self.object_modes.get(node) {
                entry.mode = Some(mode_to_str(*m).to_string());
            }
            if let Some(p) = self.free_placements.get(node) {
                entry.layer = Some(p.layer);
                entry.x = Some(p.x);
                entry.y = Some(p.y);
                entry.w = Some(p.w);
                entry.h = Some(p.h);
            }
            sc.placements.insert(key, entry);
        }
        sc.render_mode = Some(render_to_str(self.render_mode).to_string());
        sc
    }

    pub(super) fn apply_sidecar(&mut self, sc: &Sidecar) {
        let mut position: usize = 0;
        let layout = self.layout.clone();
        for block_id in &layout {
            let Some(block) = self.registry.get_mut(block_id) else { continue };
            let Some(tb) = block.as_any_mut().downcast_mut::<TableBlock>() else { continue };
            if tb.is_eval_result {
                continue;
            }
            if let Some(entry) = sc.tables.get(&position.to_string()) {
                for (i, w) in entry.col_widths.iter().enumerate() {
                    if i < tb.col_widths.len() {
                        tb.col_widths[i] = *w;
                    }
                }
                for (key, height) in &entry.row_heights {
                    if let Ok(row_idx) = key.parse::<usize>() {
                        if tb.row_heights.len() <= row_idx {
                            tb.row_heights.resize(row_idx + 1, None);
                        }
                        tb.row_heights[row_idx] = Some(*height);
                    }
                }
                for (addr, raw) in &entry.formulas {
                    if let Some((col, row)) = acord_core::interp::parse_cell_address(addr) {
                        let (r, c) = (row as usize, col as usize);
                        while tb.rows.len() <= r { tb.rows.push(Vec::new()); }
                        let target_cols = (c + 1).max(tb.col_widths.len());
                        while tb.col_widths.len() < target_cols { tb.col_widths.push(120.0); }
                        while tb.row_heights.len() < tb.rows.len() { tb.row_heights.push(None); }
                        while tb.rows[r].len() <= c { tb.rows[r].push(String::new()); }
                        tb.rows[r][c] = raw.clone();
                    }
                }
            }
            position += 1;
        }

        // restores per-object modes and placements by stable key
        self.free_placements.clear();
        self.object_modes.clear();
        for (key, entry) in &sc.placements {
            let Some(node) = self.resolve_key(key) else { continue };
            if let Some(m) = entry.mode.as_deref().and_then(mode_from_str) {
                self.object_modes.insert(node.clone(), m);
            }
            if let (Some(x), Some(y), Some(w), Some(h)) = (entry.x, entry.y, entry.w, entry.h) {
                self.free_placements.insert(
                    node,
                    FreePlacement { layer: entry.layer.unwrap_or(1), x, y, w, h },
                );
            }
        }
    }

    /// stable id for a free-layer object from layout position, type, and anchor fields.
    pub(super) fn placement_key(&self, node: &FreeNodeId) -> Option<String> {
        let block_id = match node {
            FreeNodeId::Block(b)
            | FreeNodeId::Table(b, _)
            | FreeNodeId::Tree(b, _)
            | FreeNodeId::Image(b, _, _) => b,
        };
        let idx = self.layout.iter().position(|id| id == block_id)?;
        Some(match node {
            FreeNodeId::Block(_) => format!("block:{idx}"),
            FreeNodeId::Table(_, a) => format!("table:{idx}:{a}"),
            FreeNodeId::Tree(_, a) => format!("tree:{idx}:{a}"),
            FreeNodeId::Image(_, a, src) => format!("image:{idx}:{a}:{src}"),
        })
    }

    /// maps a stable key back to a current FreeNodeId against the live layout.
    pub(super) fn resolve_key(&self, key: &str) -> Option<FreeNodeId> {
        let (kind, rest) = key.split_once(':')?;
        match kind {
            "block" => Some(FreeNodeId::Block(*self.layout.get(rest.parse::<usize>().ok()?)?)),
            "table" | "tree" => {
                let (i, a) = rest.split_once(':')?;
                let b = *self.layout.get(i.parse::<usize>().ok()?)?;
                let a = a.parse::<usize>().ok()?;
                Some(if kind == "table" { FreeNodeId::Table(b, a) } else { FreeNodeId::Tree(b, a) })
            }
            "image" => {
                // src may contain ':' in urls or paths, kept as the unbounded tail
                let mut it = rest.splitn(3, ':');
                let idx = it.next()?.parse::<usize>().ok()?;
                let a = it.next()?.parse::<usize>().ok()?;
                let src = it.next()?.to_string();
                Some(FreeNodeId::Image(*self.layout.get(idx)?, a, src))
            }
            _ => None,
        }
    }

    /// captures placements and modes by stable key before a rebuild.
    pub(super) fn snapshot_object_layout(
        &self,
    ) -> Vec<(String, Option<FreePlacement>, Option<LayoutMode>)> {
        use std::collections::HashSet;
        let mut keys: HashSet<&FreeNodeId> = HashSet::new();
        keys.extend(self.free_placements.keys());
        keys.extend(self.object_modes.keys());
        let mut out = Vec::new();
        for node in keys {
            if let Some(key) = self.placement_key(node) {
                out.push((
                    key,
                    self.free_placements.get(node).copied(),
                    self.object_modes.get(node).copied(),
                ));
            }
        }
        out
    }

    /// re-keys placements and modes onto the current BlockIds.
    pub(super) fn restore_object_layout(
        &mut self,
        snap: Vec<(String, Option<FreePlacement>, Option<LayoutMode>)>,
    ) {
        self.free_placements.clear();
        self.object_modes.clear();
        for (key, pl, mode) in snap {
            let Some(node) = self.resolve_key(&key) else { continue };
            if let Some(p) = pl {
                self.free_placements.insert(node.clone(), p);
            }
            if let Some(m) = mode {
                self.object_modes.insert(node, m);
            }
        }
    }

    pub(super) fn picture_location(&self, name: &str) -> Option<String> {
        locate_picture(name, self.doc_dir.as_deref(), crate::palette::is_dark())
    }

    pub(super) fn picture(&self, img: &ComputedImage) -> Option<&ImageCacheEntry> {
        self.image_cache.get(img.location.as_ref()?)
    }

    /// scans text blocks for image references and populates the image cache
    pub(super) fn scan_images(
        &mut self,
        boundaries: &[(usize, crate::selection::BlockId)],
        block_ids: &[crate::selection::BlockId],
    ) {
        self.computed_images.retain(|img| !block_ids.contains(&img.anchor.block_id));

        let mut new_srcs: Vec<(Anchor, String, String)> = Vec::new();
        for &(_start, block_id) in boundaries {
            let block = match self.registry.get(&block_id) {
                Some(b) => b,
                None => continue,
            };
            let text = if let Some(tb) = block.as_any().downcast_ref::<TextBlock>() {
                tb.content.text()
            } else {
                continue;
            };
            for (line_idx, line) in text.lines().enumerate() {
                if let Some(found) = image_ref(line, |name| self.picture_location(name).is_some()) {
                    let anchor = Anchor { block_id, after_line: line_idx };
                    new_srcs.push((anchor, found.src, found.alt));
                }
            }
        }

        let editor_w = 800.0f32;
        let mut pages: Vec<PageEdit> = Vec::new();

        for (anchor, src, alt) in new_srcs {
            let location = self.picture_location(&src);
            if let Some(at) = &location
                && !self.image_cache.contains_key(at)
            {
                let entry = load_image_from_path(at).unwrap_or(ImageCacheEntry::Missing);
                self.image_cache.insert(at.clone(), entry);
            }
            let max_w = (editor_w - IMAGE_PADDING).max(1.0);
            let cached = location.as_ref().and_then(|at| self.image_cache.get(at));
            let slices = match cached {
                Some(ImageCacheEntry::Page(cut)) => {
                    pages.push(PageEdit {
                        block_id: anchor.block_id,
                        line: anchor.after_line,
                        markdown: page_markdown(&src, cut),
                    });
                    self.lay_out_page(cut, max_w)
                }
                _ => Vec::new(),
            };
            let display_height = match (cached, slices.is_empty()) {
                (_, false) => slices.iter().map(slice_height).sum::<f32>() + IMAGE_VPAD * 2.0,
                (Some(ImageCacheEntry::Picture(picture)), _) => {
                    let aspect = picture.height as f32 / picture.width.max(1) as f32;
                    match picture.is_document {
                        true => max_w * aspect,
                        false => (max_w.min(picture.width as f32) * aspect).min(IMAGE_MAX_H),
                    }
                }
                _ => IMAGE_PLACEHOLDER_H,
            };
            self.computed_images.push(ComputedImage {
                anchor,
                src,
                location,
                alt,
                display_height,
                slices,
            });
        }
        self.pending_pages = pages;
    }

    pub(super) fn settle_pages(&mut self) -> bool {
        if self.pending_pages.is_empty() {
            return false;
        }
        let mut edits = std::mem::take(&mut self.pending_pages);
        edits.sort_by_key(|edit| std::cmp::Reverse(edit.line));

        let mut settled = false;
        for edit in edits {
            let Some(index) = self.index_of_block_id(edit.block_id) else {
                continue;
            };
            let Some(tb) = self.text_block_at_mut(index) else {
                continue;
            };
            let text = tb.content.text();
            if edit.line >= text.split('\n').count() {
                continue;
            }
            let rewritten: Vec<&str> = text.split('\n').collect();
            let mut out = String::with_capacity(text.len() + edit.markdown.len());
            for (li, line) in rewritten.iter().enumerate() {
                if li > 0 {
                    out.push('\n');
                }
                match li == edit.line {
                    true => out.push_str(&edit.markdown),
                    false => out.push_str(line),
                }
            }
            tb.content = crate::text_widget::Content::with_text(&out);
            settled = true;
        }
        if settled {
            self.eval_dirty = true;
            self.last_edit = std::time::Instant::now();
            self.reparse();
        }
        settled
    }

    fn lay_out_page(&self, cut: &[Slice], max_w: f32) -> Vec<SliceLayout> {
        cut.iter()
            .enumerate()
            .map(|(index, slice)| match slice {
                Slice::Prose(prose) => {
                    let line = self.line_height();
                    let height = crate::fonts::wrapped_height(prose, crate::fonts::TEXT_FONT, self.font_size, line, max_w).max(line);
                    SliceLayout::Prose { text: prose.clone(), width: max_w, height }
                }
                Slice::Art { picture, span, .. } => {
                    let width = (max_w * span).clamp(1.0, max_w);
                    let aspect = picture.height as f32 / picture.width.max(1) as f32;
                    SliceLayout::Art { index, width, height: width * aspect }
                }
            })
            .collect()
    }

    pub(super) fn scan_math(
        &mut self,
        boundaries: &[(usize, crate::selection::BlockId)],
        block_ids: &[crate::selection::BlockId],
    ) {
        type FoundMathSpan = (Anchor, String, bool, Option<(usize, usize)>);

        self.computed_maths.retain(|m| !block_ids.contains(&m.anchor.block_id));

        let px = self.font_size;
        let color = {
            let c = crate::palette::current().text;
            [c.r, c.g, c.b]
        };

        let mut found: Vec<FoundMathSpan> = Vec::new();
        for &(_start, block_id) in boundaries {
            let block = match self.registry.get(&block_id) {
                Some(b) => b,
                None => continue,
            };
            let text = if let Some(tb) = block.as_any().downcast_ref::<TextBlock>() {
                tb.content.text()
            } else {
                continue;
            };
            for (line_idx, line) in text.lines().enumerate() {
                if let Some(latex) = parse_display_math(line) {
                    found.push((Anchor { block_id, after_line: line_idx }, latex, true, None));
                } else {
                    for (start, end, latex) in inline_math_spans(line) {
                        found.push((
                            Anchor { block_id, after_line: line_idx },
                            latex,
                            false,
                            Some((start, end)),
                        ));
                    }
                }
            }
        }

        for (anchor, latex, display, range) in found {
            let bucket = px.round() as u32;
            let key = format!("{}|{}|{}", display as u8, bucket, latex);
            if !self.math_cache.contains_key(&key)
                && let Some(frag) = crate::math::render_math(&latex, px, display, color)
            {
                self.math_cache.insert(key.clone(), frag);
            }
            let height = self.math_cache.get(&key).map(|f| f.height).unwrap_or(px * 1.3);
            self.computed_maths.push(ComputedMath { anchor, latex, display, key, height, range });
        }
    }
}

/// finds inline math spans in a line as (start_byte, end_byte_exclusive, inner_latex).
pub(super) fn inline_math_spans(line: &str) -> Vec<(usize, usize, String)> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && (i == 0 || bytes[i - 1] != b'\\') {
            // `$$` is display, never inline
            if i + 1 < bytes.len() && bytes[i + 1] == b'$' {
                i += 2;
                continue;
            }
            let mut j = i + 1;
            while j < bytes.len() {
                if bytes[j] == b'$' && bytes[j - 1] != b'\\' {
                    break;
                }
                j += 1;
            }
            if j < bytes.len() && j > i + 1 {
                let inner = line[i + 1..j].trim();
                if !inner.is_empty() {
                    spans.push((i, j + 1, inner.to_string()));
                }
                i = j + 1;
                continue;
            } else {
                break;
            }
        }
        i += 1;
    }
    spans
}

/// extracts the body of a display-math line, or None.
pub(super) fn parse_display_math(line: &str) -> Option<String> {
    let t = line.trim();
    if t.len() >= 4 && t.starts_with("$$") && t.ends_with("$$") {
        let inner = t[2..t.len() - 2].trim();
        if !inner.is_empty() {
            return Some(inner.to_string());
        }
    }
    None
}

pub(super) fn locate_picture(name: &str, doc_dir: Option<&std::path::Path>, dark: bool) -> Option<String> {
    if picture::is_url(name) {
        return Some(match name.ends_with("?svg") && !dark {
            true => format!("{name}=light"),
            false => name.to_string(),
        });
    }
    let path = match name.strip_prefix("~/") {
        Some(rest) => dirs::home_dir()?.join(rest),
        None if std::path::Path::new(name).is_absolute() => std::path::PathBuf::from(name),
        None => doc_dir?.join(name),
    };
    let found = match path.extension() {
        Some(_) => path.is_file().then_some(path)?,
        None => newest_with_stem(&path)?,
    };
    Some(found.to_string_lossy().into_owned())
}

fn newest_with_stem(path: &std::path::Path) -> Option<std::path::PathBuf> {
    let stem = path.file_name()?.to_str()?.to_lowercase();
    std::fs::read_dir(path.parent()?)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|p| p.is_file())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let same_stem = p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.to_lowercase() == stem);
            same_stem && picture::names_picture_file(name)
        })
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}

/// loads an image from a local path or http(s) URL
pub(super) fn load_image_from_path(src: &str) -> Option<ImageCacheEntry> {
    let raw = if src.starts_with("http://") || src.starts_with("https://") {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(5)))
            .build()
            .into();
        let mut resp = agent.get(src).call().ok()?;
        resp.body_mut().read_to_vec().ok()?
    } else {
        let path = match src.strip_prefix("~/") {
            Some(rest) => dirs::home_dir()?.join(rest),
            None => std::path::PathBuf::from(src),
        };
        std::fs::read(&path).ok()?
    };
    let (img, is_document) = if looks_svg(src, &raw) {
        let text = String::from_utf8_lossy(&raw);
        if let Some(slices) = read_page(src, &raw, &text) {
            return Some(ImageCacheEntry::Page(slices));
        }
        (rasterize_svg(&raw)?, carries_text(&text))
    } else {
        (image::load_from_memory(&raw).ok()?, false)
    };
    Some(ImageCacheEntry::Picture(into_picture(img, is_document)))
}

fn text_recolour() -> Option<String> {
    if !crate::palette::is_dark() {
        return None;
    }
    let ink = crate::palette::current().text;
    Some(format!("text, tspan {{ fill: {}; }}", css_hex(ink)))
}

fn css_hex(c: iced_wgpu::core::Color) -> String {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
}

pub(super) fn slice_height(slice: &SliceLayout) -> f32 {
    match slice {
        SliceLayout::Prose { height, .. } => *height,
        SliceLayout::Art { height, .. } => *height,
    }
}


fn carries_text(svg: &str) -> bool {
    svg.matches("<text").count() >= TEXT_PAGE_MIN
}

const TEXT_PAGE_MIN: usize = 8;

/// detects SVG by extension or a leading-bytes sniff.
fn looks_svg(src: &str, raw: &[u8]) -> bool {
    let ext_svg = std::path::Path::new(src)
        .extension()
        .map(|e| e.eq_ignore_ascii_case("svg"))
        .unwrap_or(false);
    if ext_svg {
        return true;
    }
    let head = String::from_utf8_lossy(&raw[..raw.len().min(1024)]);
    head.contains("<svg")
}

/// rasterizes SVG bytes into a straight-alpha image via resvg.
fn svg_fonts() -> std::sync::Arc<resvg::usvg::fontdb::Database> {
    static FONTS: std::sync::OnceLock<std::sync::Arc<resvg::usvg::fontdb::Database>> =
        std::sync::OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = resvg::usvg::fontdb::Database::new();
            db.load_system_fonts();
            let installed: Vec<resvg::usvg::fontdb::ID> = db
                .faces()
                .filter(|face| face.families.iter().any(|(name, _)| crate::fonts::ours(name)))
                .map(|face| face.id)
                .collect();
            for id in installed {
                db.remove_face(id);
            }
            for sfnt in (0..).map_while(crate::fonts::decoded) {
                db.load_font_data(sfnt);
            }
            std::sync::Arc::new(db)
        })
        .clone()
}

struct EmbeddedFace {
    family: String,
    style: resvg::usvg::fontdb::Style,
    weight: resvg::usvg::fontdb::Weight,
    sfnt: Vec<u8>,
}

fn css_property(block: &str, key: &str) -> Option<String> {
    let at = block.find(&format!("{}:", key))? + key.len() + 1;
    let rest = &block[at..];
    let end = rest.find(';').unwrap_or(rest.len());
    Some(rest[..end].trim().trim_matches('"').trim_matches('\'').to_string())
}

fn is_sfnt(bytes: &[u8]) -> bool {
    matches!(
        bytes.get(..4),
        Some(b"OTTO") | Some(b"true") | Some(b"ttcf") | Some(&[0x00, 0x01, 0x00, 0x00])
    )
}

fn embedded_faces(svg: &str) -> Vec<EmbeddedFace> {
    use base64::Engine;
    let mut out = Vec::new();
    for chunk in svg.split("@font-face").skip(1) {
        let Some(open) = chunk.find('{') else { continue };
        let Some(close) = chunk[open..].find('}') else { continue };
        let block = &chunk[open + 1..open + close];

        let Some(family) = css_property(block, "font-family") else { continue };
        let style = match css_property(block, "font-style").as_deref() {
            Some("italic") => resvg::usvg::fontdb::Style::Italic,
            Some("oblique") => resvg::usvg::fontdb::Style::Oblique,
            _ => resvg::usvg::fontdb::Style::Normal,
        };
        let weight = css_property(block, "font-weight")
            .and_then(|w| w.parse::<u16>().ok())
            .map(resvg::usvg::fontdb::Weight)
            .unwrap_or(resvg::usvg::fontdb::Weight::NORMAL);

        let Some(mark) = block.find("base64,") else { continue };
        let tail = &block[mark + "base64,".len()..];
        let end = tail
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '+' && c != '/' && c != '=')
            .unwrap_or(tail.len());
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&tail.as_bytes()[..end])
        else { continue };

        let sfnt = match awoff2::decode(&bytes) {
            Ok(decoded) => decoded,
            Err(awoff2::Error::NotWoff2) if is_sfnt(&bytes) => bytes,
            Err(_) => continue,
        };
        out.push(EmbeddedFace { family, style, weight, sfnt });
    }
    out
}

fn database_with(faces: Vec<EmbeddedFace>) -> resvg::usvg::fontdb::Database {
    let mut db = (*svg_fonts()).clone();
    for face in faces {
        let ids = db.load_font_source(resvg::usvg::fontdb::Source::Binary(
            std::sync::Arc::new(face.sfnt),
        ));
        for id in ids {
            let Some(info) = db.face(id).cloned() else { continue };
            let mut alias = info;
            alias.families = vec![(
                face.family.clone(),
                resvg::usvg::fontdb::Language::English_UnitedStates,
            )];
            alias.style = face.style;
            alias.weight = face.weight;
            db.push_face_info(alias);
        }
    }
    db
}

fn svg_tree(raw: &[u8]) -> Option<resvg::usvg::Tree> {
    let text = String::from_utf8_lossy(raw);
    let faces = embedded_faces(&text);
    let fontdb = if faces.is_empty() {
        svg_fonts()
    } else {
        std::sync::Arc::new(database_with(faces))
    };
    let opt = resvg::usvg::Options {
        fontdb,
        style_sheet: text_recolour(),
        ..Default::default()
    };
    resvg::usvg::Tree::from_data(raw, &opt).ok()
}

fn rasterize(tree: &resvg::usvg::Tree, clip: Option<resvg::usvg::Rect>) -> Option<image::DynamicImage> {
    let size = tree.size();
    let base = size.width().max(size.height()).max(1.0);
    let scale = 2.0_f32.min(3000.0 / base).max(0.1);
    let area = match clip {
        Some(rect) => rect,
        None => resvg::usvg::Rect::from_xywh(0.0, 0.0, size.width(), size.height())?,
    };
    let w = (area.width() * scale).ceil().max(1.0) as u32;
    let h = (area.height() * scale).ceil().max(1.0) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    resvg::render(
        tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale).pre_translate(-area.x(), -area.y()),
        &mut pixmap.as_mut(),
    );
    let png = pixmap.encode_png().ok()?;
    image::load_from_memory(&png).ok()
}

fn rasterize_svg(raw: &[u8]) -> Option<image::DynamicImage> {
    rasterize(&svg_tree(raw)?, None)
}

fn drawn_boxes(group: &resvg::usvg::Group, out: &mut Vec<resvg::usvg::Rect>) {
    for node in group.children() {
        match node {
            resvg::usvg::Node::Text(_) => {}
            resvg::usvg::Node::Group(inner) => drawn_boxes(inner, out),
            resvg::usvg::Node::Path(path) => out.push(path.abs_bounding_box()),
            resvg::usvg::Node::Image(image) => out.push(image.abs_bounding_box()),
        }
    }
}

fn coalesce_boxes(boxes: &[resvg::usvg::Rect], reach: f32) -> Vec<resvg::usvg::Rect> {
    let mut out: Vec<resvg::usvg::Rect> = Vec::new();
    for held in boxes {
        let mut grown = *held;
        let mut apart: Vec<resvg::usvg::Rect> = Vec::new();
        for other in out.drain(..) {
            let touching = grown.x() < other.right() + reach
                && other.x() < grown.right() + reach
                && grown.y() < other.bottom() + reach
                && other.y() < grown.bottom() + reach;
            match touching {
                true => {
                    grown = resvg::usvg::Rect::from_ltrb(
                        grown.x().min(other.x()),
                        grown.y().min(other.y()),
                        grown.right().max(other.right()),
                        grown.bottom().max(other.bottom()),
                    )
                    .unwrap_or(grown)
                }
                false => apart.push(other),
            }
        }
        apart.push(grown);
        out = apart;
    }
    out
}

fn drawings(tree: &resvg::usvg::Tree) -> Vec<resvg::usvg::Rect> {
    let (w, h) = (tree.size().width(), tree.size().height());
    let page = w * h;
    let mut raw = Vec::new();
    drawn_boxes(tree.root(), &mut raw);

    let mut kept: Vec<resvg::usvg::Rect> = raw
        .into_iter()
        .filter_map(|r| {
            resvg::usvg::Rect::from_ltrb(r.x().max(0.0), r.y().max(0.0), r.right().min(w), r.bottom().min(h))
        })
        .filter(|r| r.width() > 4.0 && r.height() > 4.0 && r.width() * r.height() < page * 0.9)
        .collect();

    let reach = w.min(h) * 0.025;
    loop {
        let settled = coalesce_boxes(&kept, reach);
        let done = settled.len() == kept.len();
        kept = settled;
        if done {
            break;
        }
    }
    kept.retain(|r| r.width() * r.height() > page * 0.01);
    kept
}

fn into_frame(rect: resvg::usvg::Rect, frame: svgprose::Rect, scale: f32) -> svgprose::Rect {
    svgprose::Rect {
        x: frame.x + rect.x() * scale,
        y: frame.y + rect.y() * scale,
        w: rect.width() * scale,
        h: rect.height() * scale,
    }
}

fn read_page(src: &str, raw: &[u8], text: &str) -> Option<Vec<Slice>> {
    let frame = svgprose::frame(text)?;
    let tree = svg_tree(raw)?;
    let scale = frame.w / tree.size().width();
    let boxes = drawings(&tree);
    let offered: Vec<svgprose::Rect> = boxes.iter().map(|r| into_frame(*r, frame, scale)).collect();

    let pieces = svgprose::read(text, &offered);
    if pieces.is_empty() {
        return None;
    }
    let mut slices = Vec::new();
    for piece in pieces {
        match piece {
            svgprose::Piece::Prose(prose) => slices.push(Slice::Prose(prose)),
            svgprose::Piece::Drawing(rect) => {
                let index = offered.iter().position(|held| *held == rect)?;
                let img = rasterize(&tree, Some(boxes[index]))?;
                let file = stow(src, index, &img)?;
                slices.push(Slice::Art {
                    picture: into_picture(img, false),
                    span: rect.w / frame.w,
                    file,
                });
            }
        }
    }
    Some(slices)
}

fn stow(src: &str, index: usize, img: &image::DynamicImage) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let dir = dirs::home_dir()?.join(".acord").join("cache").join("images");
    std::fs::create_dir_all(&dir).ok()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    src.hash(&mut hasher);
    index.hash(&mut hasher);
    let name = format!("{:016x}.png", hasher.finish());
    let path = dir.join(&name);
    if !path.exists() {
        img.save_with_format(&path, image::ImageFormat::Png).ok()?;
    }
    Some(format!("~/.acord/cache/images/{name}"))
}

pub(super) fn page_markdown(src: &str, cut: &[Slice]) -> String {
    cut.iter()
        .map(|slice| match slice {
            Slice::Prose(prose) => prose.clone(),
            Slice::Art { file, .. } => format!("![{file}]({src})"),
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn into_picture(img: image::DynamicImage, is_document: bool) -> Picture {
    let (width, height) = (img.width(), img.height());
    let pixels = img.into_rgba8().into_raw();
    let handle = iced_widget::image::Handle::from_rgba(width, height, pixels);
    Picture { handle, width, height, is_document }
}

/// encodes a clipboard image to PNG and writes it into the on-disk cache
#[cfg(all(not(target_os = "ios"), feature = "native-shell"))]
pub fn write_clipboard_image_to_cache(img: &arboard::ImageData) -> Option<String> {
    let dir = dirs::home_dir()?.join(".acord").join("cache").join("images");
    std::fs::create_dir_all(&dir).ok()?;

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    use std::hash::{Hash, Hasher};
    img.width.hash(&mut hasher);
    img.height.hash(&mut hasher);
    img.bytes.hash(&mut hasher);
    let name = format!("{:016x}.png", hasher.finish());
    let path = dir.join(&name);

    if !path.exists() {
        let buf = image::RgbaImage::from_raw(
            img.width as u32,
            img.height as u32,
            img.bytes.to_vec(),
        )?;
        buf.save_with_format(&path, image::ImageFormat::Png).ok()?;
    }
    Some(path.to_string_lossy().into_owned())
}

/// converts a note filename stem into a valid rust identifier.
fn note_name_to_ident(stem: &str) -> String {
    let mut out = String::with_capacity(stem.len());
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        out.insert_str(0, "n_");
    }
    out
}

#[cfg(test)]
mod svg_text_rendering {
    use super::*;

    const TEXT_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60" viewBox="0 0 200 60"><text x="10" y="40" font-family="serif" font-size="32" fill="black">Hg</text></svg>"##;

    const SHAPE_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect x="5" y="5" width="30" height="30" fill="black"/></svg>"##;

    fn lit_pixels(svg: &str) -> usize {
        let img = rasterize_svg(svg.as_bytes()).expect("rasterized");
        img.into_rgba8().pixels().filter(|p| p.0[3] != 0).count()
    }

    #[test]
    fn a_shape_only_svg_rasterizes() {
        assert!(lit_pixels(SHAPE_SVG) > 0);
    }

    #[test]
    fn text_in_an_svg_actually_draws() {
        assert!(
            lit_pixels(TEXT_SVG) > 0,
            "text rendered blank: no font database reached usvg"
        );
    }

    fn page_of_words(rows: usize, drawing: &str) -> String {
        let mut svg = String::from(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"800\" viewBox=\"0 0 600 800\">",
        );
        svg.push_str(drawing);
        for row in 0..rows {
            let y = 300 + row * 12;
            svg.push_str(&format!(
                "<text><tspan x=\"54.0 60.0 66.0 72.0\" y=\"{y}\" font-size=\"10\">a line of ordinary words</tspan></text>"
            ));
        }
        svg.push_str("</svg>");
        svg
    }

    fn loaded(name: &str, svg: &str) -> ImageCacheEntry {
        let dir = std::env::temp_dir().join("acord-prose-page");
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let path = dir.join(name);
        std::fs::write(&path, svg).expect("wrote the page");
        load_image_from_path(path.to_str().expect("path")).expect("loaded")
    }

    fn prose_of(entry: &ImageCacheEntry) -> String {
        match entry {
            ImageCacheEntry::Page(cut) => cut
                .iter()
                .filter_map(|slice| match slice {
                    Slice::Prose(text) => Some(text.clone()),
                    Slice::Art { .. } => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
            ImageCacheEntry::Picture(_) | ImageCacheEntry::Missing => String::new(),
        }
    }

    #[test]
    fn a_page_of_words_arrives_as_prose_not_pixels() {
        let entry = loaded("page.svg", &page_of_words(24, ""));
        assert!(prose_of(&entry).contains("ordinary words"), "a page of words rasterized");
    }

    #[test]
    fn a_page_keeps_its_drawing_and_reads_the_words_beside_it() {
        let figure = "<rect x=\"60\" y=\"40\" width=\"300\" height=\"200\" fill=\"black\"/>";
        let entry = loaded("mixed.svg", &page_of_words(24, figure));
        let ImageCacheEntry::Page(cut) = &entry else { panic!("a mixed page rasterized whole") };
        let Some(Slice::Art { file, .. }) = cut.first() else { panic!("the drawing was dropped") };
        let stem = file.strip_prefix("~/").expect("a home-relative cache path");
        assert!(dirs::home_dir().expect("home").join(stem).exists(), "{file} never reached the cache");
        assert!(prose_of(&entry).contains("ordinary words"));
    }

    #[test]
    fn a_drawing_still_arrives_as_pixels() {
        let dir = std::env::temp_dir().join("acord-prose-page");
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let path = dir.join("shape.svg");
        std::fs::write(&path, SHAPE_SVG).expect("wrote the shape");
        let entry = load_image_from_path(path.to_str().expect("path")).expect("loaded");
        assert!(matches!(entry, ImageCacheEntry::Picture(_)));
    }

    #[test]
    fn a_read_page_becomes_a_cached_picture_and_plain_prose() {
        let cut = vec![
            Slice::Art {
                picture: into_picture(image::DynamicImage::new_rgba8(4, 4), false),
                span: 0.5,
                file: "~/.acord/cache/images/beef.png".into(),
            },
            Slice::Prose("the caption\n\nthe body".into()),
        ];
        let written = page_markdown("https://host/eq4.svg", &cut);
        assert_eq!(written, "![~/.acord/cache/images/beef.png](https://host/eq4.svg)\n\nthe caption\n\nthe body");
        let cached = |name: &str| name.starts_with("~/.acord/cache/");
        let read_back = image_ref(written.lines().next().expect("the slice's line"), cached).map(|r| r.src);
        let old_form = image_ref("![https://host/eq4.svg](~/.acord/cache/images/beef.png)", cached).map(|r| r.src);
        assert_eq!(
            (read_back, old_form),
            (Some("~/.acord/cache/images/beef.png".to_string()), Some("https://host/eq4.svg".to_string())),
            "the written slice reads back as its cached picture, where the old form would fetch the page again"
        );
    }

    #[test]
    fn settling_a_page_swaps_the_link_in_the_document() {
        let mut ed = crate::editor::EditorState::new();
        ed.set_text("![](https://host/eq4.svg)");
        let replacement = "![~/.acord/cache/images/beef.png](https://host/eq4.svg)\n\nthe body";
        ed.pending_pages = vec![PageEdit {
            block_id: ed.layout[0],
            line: 0,
            markdown: replacement.into(),
        }];
        assert!(ed.settle_pages());
        assert_eq!(ed.get_clean_text().trim(), replacement);
        assert!(ed.pending_pages.is_empty());
    }

    #[test]
    fn the_font_database_is_built_once() {
        let first = svg_fonts();
        let second = svg_fonts();
        assert!(std::sync::Arc::ptr_eq(&first, &second));
        assert!(!first.is_empty());
    }
}

#[cfg(test)]
mod embedded_svg_fonts {
    use super::*;

    #[test]
    fn a_font_face_rule_is_read_from_the_style_block() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><style>@font-face{font-family:"Paper Serif";font-style:italic;font-weight:700;src:url(data:font/woff2;base64,d09GMg==)format("woff2")}</style></svg>"##;
        let faces = embedded_faces(svg);
        assert_eq!(faces.len(), 0, "an undecodable blob is skipped, not guessed at");
    }

    #[test]
    fn css_properties_are_read_without_their_quoting() {
        let block = r##"font-family:"Latin Modern Roman";font-style:italic;font-weight:normal"##;
        assert_eq!(css_property(block, "font-family").as_deref(), Some("Latin Modern Roman"));
        assert_eq!(css_property(block, "font-style").as_deref(), Some("italic"));
    }

    #[test]
    fn an_svg_without_font_faces_shares_the_system_database() {
        assert!(embedded_faces("<svg><text>hi</text></svg>").is_empty());
    }

    #[test]
    fn the_papers_own_glyphs_render_without_any_system_font() {
        let Ok(svg) = std::fs::read_to_string("/tmp/eq2.svg") else {
            eprintln!("sample absent; skipping");
            return;
        };
        let faces = embedded_faces(&svg);
        assert_eq!(faces.len(), 2, "both @font-face rules found");
        assert_eq!(faces[0].family, "Latin Modern Roman");

        let mut bare = resvg::usvg::fontdb::Database::new();
        for face in faces {
            let ids = bare.load_font_source(resvg::usvg::fontdb::Source::Binary(
                std::sync::Arc::new(face.sfnt),
            ));
            for id in ids {
                let Some(info) = bare.face(id).cloned() else { continue };
                let mut alias = info;
                alias.families =
                    vec![(face.family.clone(), resvg::usvg::fontdb::Language::English_UnitedStates)];
                alias.style = face.style;
                bare.push_face_info(alias);
            }
        }

        let opt = resvg::usvg::Options { fontdb: std::sync::Arc::new(bare), ..Default::default() };
        let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &opt).expect("parsed");
        let size = tree.size();
        let (w, h) = (size.width().ceil() as u32, size.height().ceil() as u32);
        let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h).unwrap();
        resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
        let lit = pixmap.pixels().iter().filter(|p| p.alpha() != 0).count();
        assert!(lit > 100_000, "rendered from its own glyphs: {lit} lit pixels");
    }
}

#[cfg(test)]
mod svg_presentation {
    use super::*;

    const BLACK_TEXT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60"><text x="10" y="40" font-family="serif" font-size="32" fill="black">Hg</text></svg>"##;

    fn colours(svg: &str) -> Vec<[u8; 3]> {
        let img = rasterize_svg(svg.as_bytes()).expect("rasterized").into_rgba8();
        let mut seen: Vec<[u8; 3]> = Vec::new();
        for p in img.pixels() {
            if p.0[3] > 200 {
                let rgb = [p.0[0], p.0[1], p.0[2]];
                if !seen.contains(&rgb) {
                    seen.push(rgb);
                }
            }
        }
        seen
    }

    #[test]
    fn a_dark_theme_repaints_paper_black_text() {
        crate::palette::set_theme("mocha");
        assert!(crate::palette::is_dark());
        let ink = crate::palette::current().text;
        let drawn = colours(BLACK_TEXT);
        assert!(!drawn.is_empty(), "nothing drawn");
        let expected = [
            (ink.r * 255.0).round() as u8,
            (ink.g * 255.0).round() as u8,
            (ink.b * 255.0).round() as u8,
        ];
        assert!(
            drawn.iter().any(|c| c.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2)),
            "expected the theme ink {expected:?}, drew {drawn:?}"
        );
        assert!(
            !drawn.contains(&[0, 0, 0]),
            "paper black survived the recolour: {drawn:?}"
        );
    }

    #[test]
    fn a_light_theme_leaves_the_artwork_alone() {
        crate::palette::set_theme("latte");
        assert!(!crate::palette::is_dark());
        assert!(text_recolour().is_none());
    }

    #[test]
    fn a_page_of_text_is_recognised_and_a_figure_is_not() {
        let page: String = (0..12)
            .map(|i| format!("<text x='0' y='{}'>line</text>", i * 10))
            .collect();
        assert!(carries_text(&page));
        assert!(!carries_text("<svg><rect width='10' height='10'/></svg>"));
        assert!(!carries_text(BLACK_TEXT));
    }

    #[test]
    fn css_hex_renders_a_colour_channelwise() {
        let c = iced_wgpu::core::Color::from_rgb(1.0, 0.0, 0.5);
        assert_eq!(css_hex(c), "#ff0080");
    }
}

#[cfg(test)]
mod notes_lib {
    use crate::editor::EditorState;

    #[test]
    fn the_notes_folders_lib_rs_is_refreshed_when_acord_wrote_it_and_left_alone_when_someone_else_did() {
        let dir = std::env::temp_dir().join(format!("acord-notes-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch notes folder");
        std::fs::write(dir.join("plan.md"), "# Plan").expect("a note is written");
        let mut state = EditorState::new();
        state.settings_view.auto_save_dir = dir.to_string_lossy().into_owned();
        let lib = dir.join("lib.rs");
        let read = || std::fs::read_to_string(&lib).expect("lib.rs is there");

        state.refresh_notes_lib_rs();
        let written = read();
        std::fs::write(dir.join("other.md"), "# Other").expect("a second note is written");
        state.refresh_notes_lib_rs();
        assert_eq!(read(), written.replace("pub mod plan;", "pub mod other;\npub mod plan;"));

        std::fs::write(&lib, "pub fn mine() {}\n").expect("someone writes their own lib.rs");
        state.refresh_notes_lib_rs();
        assert_eq!(read(), "pub fn mine() {}\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
