use crate::heading_block::HeadingBlock;
use crate::sidecar::{self, Sidecar, TableSidecar};
use crate::table_block::TableBlock;
use crate::text_block::TextBlock;

use super::types::{Anchor, ComputedImage, ImageCacheEntry, IMAGE_MAX_H, IMAGE_PADDING, IMAGE_PLACEHOLDER_H};
use super::{strip_result_lines, RenderMode};

impl super::EditorState {
    pub fn load_doc(&mut self, text: &str) {
        if self.render_mode == RenderMode::Editor {
            let loaded = sidecar::extract_archive(text);
            let clean = strip_result_lines(&loaded.markdown);
            self.set_text(&clean);
            return;
        }
        let loaded = sidecar::extract_archive(text);
        let clean = strip_result_lines(&loaded.markdown);
        self.set_text(&clean);
        self.eval_results.clear();
        self.computed_tables.clear();
        self.computed_trees.clear();
        if let Some(sc) = loaded.sidecar {
            self.apply_sidecar(&sc);
        }
        if self.render_mode == RenderMode::Live || self.render_mode == RenderMode::View {
            self.run_eval_all();
        }
    }

    /// returns the clean markdown body; the archive lives in a separate channel.
    pub fn save_doc(&mut self) -> String {
        self.get_clean_text()
    }

    /// returns the archive zip bytes the shell should embed for in-library .md files.
    pub fn save_sidecar_bytes(&mut self) -> Option<Vec<u8>> {
        self.rebuild_modules();
        let sidecar = self.build_sidecar();
        let block_files = self.build_block_files();
        sidecar::build_archive_bytes(&sidecar, &block_files)
    }

    /// applies an archive zip's metadata back into the document.
    pub fn apply_sidecar_bytes(&mut self, bytes: &[u8]) {
        if let Some(sc) = sidecar::extract_archive_bytes(bytes) {
            self.apply_sidecar(&sc);
        }
    }

    /// builds the per-block `.cord` source files for the sidecar archive
    pub fn build_block_files(&self) -> Vec<sidecar::BlockFile> {
        use std::collections::HashSet;
        let mut files = Vec::with_capacity(self.modules.len());
        let mut used: HashSet<String> = HashSet::new();

        for (index, module) in self.modules.iter().enumerate() {
            let mut source_parts: Vec<String> = Vec::with_capacity(module.block_ids.len());
            let mut title = String::new();
            for &bid in &module.block_ids {
                let Some(block) = self.registry.get(&bid) else { continue };
                if title.is_empty() {
                    if let Some(hb) = block.as_any().downcast_ref::<HeadingBlock>() {
                        title = hb.text.clone();
                    }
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
        let mut sc = Sidecar::default();
        sc.version = 1;
        let mut position: usize = 0;
        for block_id in &self.layout {
            let Some(block) = self.registry.get(block_id) else { continue };
            let Some(tb) = block.as_any().downcast_ref::<TableBlock>() else { continue };
            if tb.is_eval_result {
                continue;
            }
            let entry = if tb.has_persistent_metadata() {
                let mut entry = TableSidecar::default();
                entry.col_widths = tb.col_widths.clone();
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
                if let Some((alt, src)) = parse_image_ref(line) {
                    let anchor = Anchor { block_id, after_line: line_idx };
                    new_srcs.push((anchor, src, alt));
                }
            }
        }

        let editor_w = 800.0f32; // approximate; TODO: pass actual width

        for (anchor, src, alt) in new_srcs {
            if !self.image_cache.contains_key(&src) {
                if let Some(entry) = load_image_from_path(&src) {
                    self.image_cache.insert(src.clone(), entry);
                }
            }
            let display_height = if let Some(entry) = self.image_cache.get(&src) {
                let max_w = (editor_w - IMAGE_PADDING).max(1.0);
                let scale_w = max_w.min(entry.width as f32);
                let aspect = entry.height as f32 / entry.width.max(1) as f32;
                (scale_w * aspect).min(IMAGE_MAX_H)
            } else {
                IMAGE_PLACEHOLDER_H
            };
            self.computed_images.push(ComputedImage {
                anchor,
                src,
                alt,
                display_height,
            });
        }
    }
}

/// parses a markdown image reference `![alt](src)` from a line
pub(super) fn parse_image_ref(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim_start();
    if !trimmed.starts_with("![") { return None; }
    let after_bang = &trimmed[2..];
    let close_bracket = after_bang.find(']')?;
    let alt = after_bang[..close_bracket].to_string();
    let rest = &after_bang[close_bracket + 1..];
    if !rest.starts_with('(') { return None; }
    let close_paren = rest.find(')')?;
    let src = rest[1..close_paren].trim().to_string();
    if src.is_empty() { return None; }
    Some((alt, src))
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
        let path = if src.starts_with("~/") {
            dirs::home_dir()?.join(&src[2..])
        } else {
            std::path::PathBuf::from(src)
        };
        std::fs::read(&path).ok()?
    };
    let img = image::load_from_memory(&raw).ok()?;
    let (width, height) = (img.width(), img.height());
    let rgba = img.into_rgba8();
    let pixels = rgba.into_raw();
    let handle = iced_widget::image::Handle::from_rgba(width, height, pixels);
    Some(ImageCacheEntry { handle, width, height })
}

/// encodes a clipboard image to PNG and writes it into the on-disk cache
#[cfg(not(target_os = "ios"))]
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
