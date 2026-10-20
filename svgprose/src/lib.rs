mod columns;
mod glyphs;

use columns::{Band, Span};
use std::collections::HashSet;
use std::ops::Range;

const PROSE_MIN: usize = 20;
const DRAWING_PAGE: f32 = 0.6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    fn area(&self) -> f32 {
        self.w * self.h
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Prose(String),
    Drawing(Rect),
}

#[derive(Clone, Debug)]
struct Run {
    x: Vec<f32>,
    y: f32,
    size: f32,
    italic: bool,
    text: String,
}

impl Run {
    fn start(&self) -> f32 {
        self.x.first().copied().unwrap_or(0.0)
    }

    fn end(&self) -> f32 {
        self.x.last().copied().unwrap_or(0.0) + self.size * 0.5
    }

    fn span(&self) -> Span {
        Span { start: self.start(), end: self.end() }
    }
}

#[derive(Clone, Debug)]
struct Row {
    text: String,
    start: f32,
    end: f32,
    art: Option<Rect>,
}

enum Slab {
    Text(Vec<usize>),
    Art(Rect),
}

pub fn frame(svg: &str) -> Option<Rect> {
    let doc = roxmltree::Document::parse(svg).ok()?;
    let mut edges = doc
        .root_element()
        .attribute("viewBox")?
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|piece| !piece.is_empty())
        .filter_map(|piece| piece.parse().ok());
    let rect = Rect { x: edges.next()?, y: edges.next()?, w: edges.next()?, h: edges.next()? };
    (rect.w > 0.0 && rect.h > 0.0).then_some(rect)
}

pub fn read(svg: &str, drawings: &[Rect]) -> Vec<Piece> {
    let Some(page) = frame(svg) else {
        return Vec::new();
    };
    let covered: f32 = drawings.iter().map(Rect::area).sum();
    if covered > page.area() * DRAWING_PAGE {
        return Vec::new();
    }
    let Some(mut runs) = collect(svg) else {
        return Vec::new();
    };
    settle_accents(&mut runs);
    for run in &mut runs {
        run.text = glyphs::normalise(&run.text);
    }
    runs.retain(|run| !drawings.iter().any(|rect| rides(rect, run)));
    if runs.len() < PROSE_MIN {
        return Vec::new();
    }
    assemble(&runs, drawings)
}

fn rides(rect: &Rect, run: &Run) -> bool {
    let slack = run.size;
    run.end() > rect.x - slack
        && run.start() < rect.right() + slack
        && run.y > rect.y - slack
        && run.y < rect.bottom() + slack
}

fn collect(svg: &str) -> Option<Vec<Run>> {
    let doc = roxmltree::Document::parse(svg).ok()?;
    let mut runs = Vec::new();
    for node in doc.descendants() {
        if !node.is_element() || node.tag_name().name() != "tspan" {
            continue;
        }
        let text: String = node.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect();
        if text.trim().is_empty() {
            continue;
        }
        let x: Vec<f32> = node
            .attribute("x")
            .unwrap_or("")
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        if x.is_empty() {
            continue;
        }
        let y = node
            .attribute("y")
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0);
        let size = node.attribute("font-size").and_then(|v| v.parse().ok()).unwrap_or(10.0);
        let italic = node.attribute("font-style") == Some("italic");
        runs.push(Run { x, y, size, italic, text });
    }
    Some(runs)
}

fn settle_accents(runs: &mut Vec<Run>) {
    let marks: Vec<(usize, f32, char)> = runs
        .iter()
        .enumerate()
        .filter_map(|(i, run)| glyphs::is_lone_accent(&run.text).map(|mark| (i, run.start(), mark)))
        .collect();
    if marks.is_empty() {
        return;
    }
    let mut drop: Vec<usize> = Vec::new();
    for (index, mark_x, mark) in marks {
        let mark_y = runs[index].y;
        let mut best: Option<(usize, usize, f32)> = None;
        for (j, run) in runs.iter().enumerate() {
            if j == index || glyphs::is_lone_accent(&run.text).is_some() {
                continue;
            }
            if !(0.0..=run.size * 1.2).contains(&(run.y - mark_y)) {
                continue;
            }
            for (k, gx) in run.x.iter().enumerate() {
                let offset = (gx - mark_x).abs();
                if offset < run.size * 0.6 && best.is_none_or(|(_, _, held)| offset < held) {
                    best = Some((j, k, offset));
                }
            }
        }
        if let Some((target, glyph, _)) = best {
            let spacing: String = runs[index].text.chars().filter(|c| c.is_whitespace()).collect();
            let run = &mut runs[target];
            let mut chars: Vec<char> = run.text.chars().collect();
            if glyph < chars.len() {
                chars.insert(glyph + 1, mark);
                run.text = chars.into_iter().collect();
                match spacing.is_empty() {
                    true => drop.push(index),
                    false => runs[index].text = spacing,
                }
            }
        }
    }
    drop.sort_unstable();
    for index in drop.into_iter().rev() {
        runs.remove(index);
    }
}

fn assemble(runs: &[Run], drawings: &[Rect]) -> Vec<Piece> {
    let body = median_size(runs);
    let words = vocabulary(runs);
    let slabs = stack(runs, drawings, body);
    let spans: Vec<Vec<Span>> = slabs.iter().map(|slab| spans_of(runs, slab)).collect();

    let cut = columns::gutter(&spans, body);
    let bands = match cut {
        Some(at) => columns::bands(&spans, at, body),
        None => vec![Band { rows: 0..slabs.len(), split: false }],
    };

    let mut pieces: Vec<Piece> = Vec::new();
    for band in bands {
        match cut.filter(|_| band.split) {
            Some(at) => {
                let left = lane(runs, &slabs, &band.rows, |start| start < at);
                let right = lane(runs, &slabs, &band.rows, |start| start >= at);
                pieces.extend(paragraphs(&left, body, &words));
                pieces.extend(paragraphs(&right, body, &words));
            }
            None => {
                let whole = lane(runs, &slabs, &band.rows, |_| true);
                pieces.extend(paragraphs(&whole, body, &words));
            }
        }
    }
    coalesce(pieces)
}

fn stack(runs: &[Run], drawings: &[Rect], body: f32) -> Vec<Slab> {
    let rows = rows_of(runs, body);
    let mut slabs: Vec<Slab> = rows.into_iter().map(Slab::Text).collect();
    slabs.extend(drawings.iter().copied().map(Slab::Art));
    slabs.sort_by(|a, b| top(runs, a).total_cmp(&top(runs, b)));
    let mut read: Vec<Slab> = Vec::with_capacity(slabs.len());
    let mut row: Vec<Slab> = Vec::new();
    let mut row_top = 0.0;
    for slab in slabs {
        let at = top(runs, &slab);
        if !row.is_empty() && at - row_top >= body * 0.5 {
            row.sort_by(|a, b| left(runs, a).total_cmp(&left(runs, b)));
            read.append(&mut row);
        }
        if row.is_empty() {
            row_top = at;
        }
        row.push(slab);
    }
    row.sort_by(|a, b| left(runs, a).total_cmp(&left(runs, b)));
    read.append(&mut row);
    read
}

fn left(runs: &[Run], slab: &Slab) -> f32 {
    match slab {
        Slab::Art(rect) => rect.x,
        Slab::Text(row) => row.iter().map(|&i| runs[i].start()).fold(f32::MAX, f32::min),
    }
}

fn top(runs: &[Run], slab: &Slab) -> f32 {
    match slab {
        Slab::Art(rect) => rect.y,
        Slab::Text(row) => row.iter().map(|&i| runs[i].y - runs[i].size).fold(f32::MAX, f32::min),
    }
}

fn spans_of(runs: &[Run], slab: &Slab) -> Vec<Span> {
    match slab {
        Slab::Art(rect) => vec![Span { start: rect.x, end: rect.right() }],
        Slab::Text(row) => row.iter().map(|&i| runs[i].span()).collect(),
    }
}

fn coalesce(pieces: Vec<Piece>) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for piece in pieces {
        match (out.last_mut(), piece) {
            (Some(Piece::Prose(held)), Piece::Prose(next)) => {
                held.push_str("\n\n");
                held.push_str(&next);
            }
            (_, piece) => out.push(piece),
        }
    }
    out
}

fn rows_of(runs: &[Run], body: f32) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..runs.len()).collect();
    order.sort_by(|&a, &b| runs[a].y.total_cmp(&runs[b].y).then(runs[a].start().total_cmp(&runs[b].start())));
    let full = |i: usize| runs[i].size >= body * 0.85;

    let mut lines: Vec<(f32, Vec<usize>)> = Vec::new();
    for &i in order.iter().filter(|&&i| full(i)) {
        match lines.last_mut() {
            Some((baseline, row)) if (runs[i].y - *baseline).abs() <= runs[i].size * 0.3 => row.push(i),
            _ => lines.push((runs[i].y, vec![i])),
        }
    }

    let mut orphans: Vec<(f32, Vec<usize>)> = Vec::new();
    for &i in order.iter().filter(|&&i| !full(i)) {
        match adopter(runs, &lines, i, body) {
            Some(j) => lines[j].1.push(i),
            None => match orphans.last_mut() {
                Some((baseline, row)) if (runs[i].y - *baseline).abs() <= runs[i].size * 0.3 => row.push(i),
                _ => orphans.push((runs[i].y, vec![i])),
            },
        }
    }

    lines.extend(orphans);
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut rows: Vec<Vec<usize>> = lines.into_iter().map(|(_, row)| row).collect();
    for row in &mut rows {
        row.sort_by(|&a, &b| runs[a].start().total_cmp(&runs[b].start()));
    }
    rows
}

fn adopter(runs: &[Run], lines: &[(f32, Vec<usize>)], index: usize, body: f32) -> Option<usize> {
    let run = &runs[index];
    let mut best: Option<(usize, f32)> = None;
    for (j, (baseline, row)) in lines.iter().enumerate() {
        let gap = (run.y - baseline).abs();
        if gap > body * 0.6 {
            continue;
        }
        let start = row.iter().map(|&i| runs[i].start()).fold(f32::MAX, f32::min);
        let end = row.iter().map(|&i| runs[i].end()).fold(f32::MIN, f32::max);
        if run.start() < start - body || run.end() > end + body {
            continue;
        }
        if best.is_none_or(|(_, held)| gap < held) {
            best = Some((j, gap));
        }
    }
    best.map(|(j, _)| j)
}
fn lane(runs: &[Run], slabs: &[Slab], range: &Range<usize>, keep: impl Fn(f32) -> bool) -> Vec<Row> {
    let mut out = Vec::new();
    for slab in &slabs[range.clone()] {
        match slab {
            Slab::Art(rect) => {
                if keep(rect.x) {
                    out.push(Row { text: String::new(), start: rect.x, end: rect.right(), art: Some(*rect) });
                }
            }
            Slab::Text(row) => {
                let mut text = String::new();
                let mut start = f32::MAX;
                let mut end = f32::MIN;
                for &index in row {
                    let run = &runs[index];
                    if !keep(run.start()) {
                        continue;
                    }
                    text.push_str(&emphasis(run));
                    start = start.min(run.start());
                    end = end.max(run.end());
                }
                if !text.trim().is_empty() {
                    out.push(Row { text: text.trim().to_string(), start, end, art: None });
                }
            }
        }
    }
    out
}

fn emphasis(run: &Run) -> String {
    let body = run.text.trim();
    if !run.italic || !wordy(body) {
        return run.text.clone();
    }
    let lead = if run.text.starts_with(char::is_whitespace) { " " } else { "" };
    let trail = if run.text.ends_with(char::is_whitespace) { " " } else { "" };
    format!("{lead}*{body}*{trail}")
}

fn wordy(text: &str) -> bool {
    let mut longest = 0;
    let mut streak = 0;
    for c in text.chars() {
        streak = if c.is_alphabetic() { streak + 1 } else { 0 };
        longest = longest.max(streak);
    }
    longest >= 3
}

fn paragraphs(rows: &[Row], body: f32, words: &HashSet<String>) -> Vec<Piece> {
    let text: Vec<&Row> = rows.iter().filter(|row| row.art.is_none()).collect();
    let right = text.iter().fold(f32::MIN, |m, row| m.max(row.end));
    let flowing = justified(&text, right, body);
    let edge = opener(&text, body);
    let gap = if flowing { "\n\n" } else { "\n" };

    let mut out: Vec<Piece> = Vec::new();
    let mut blocks: Vec<String> = Vec::new();
    let mut para = String::new();

    for row in rows {
        if let Some(rect) = row.art {
            if !para.is_empty() {
                blocks.push(std::mem::take(&mut para));
            }
            if !blocks.is_empty() {
                out.push(Piece::Prose(blocks.join(gap)));
                blocks.clear();
            }
            out.push(Piece::Drawing(rect));
            continue;
        }
        if !flowing {
            blocks.push(row.text.clone());
            continue;
        }
        if edge.is_some_and(|at| (row.start - at).abs() <= body * 0.5) && !para.is_empty() {
            blocks.push(std::mem::take(&mut para));
        }
        if para.is_empty() {
            para.push_str(&row.text);
        } else {
            weld(&mut para, &row.text, words);
        }
        if right - row.end > body * 1.5 && !para.is_empty() {
            blocks.push(std::mem::take(&mut para));
        }
    }
    if !para.is_empty() {
        blocks.push(para);
    }
    if !blocks.is_empty() {
        out.push(Piece::Prose(blocks.join(gap)));
    }
    out
}

fn opener(rows: &[&Row], body: f32) -> Option<f32> {
    let mut levels: Vec<(f32, usize)> = Vec::new();
    for row in rows {
        match levels.iter_mut().find(|(edge, _)| (*edge - row.start).abs() <= body * 0.5) {
            Some((_, seen)) => *seen += 1,
            None => levels.push((row.start, 1)),
        }
    }
    levels.sort_by_key(|(_, seen)| std::cmp::Reverse(*seen));
    let held = *levels.first()?;
    let rival = *levels.get(1).filter(|(_, seen)| *seen >= 2)?;
    let (near, far) = match held.0 <= rival.0 {
        true => (held, rival),
        false => (rival, held),
    };
    Some(if far.1 >= near.1 { near.0 } else { far.0 })
}

fn justified(rows: &[&Row], right: f32, body: f32) -> bool {
    rows.len() >= 4 && rows.iter().filter(|row| right - row.end <= body * 0.5).count() * 2 >= rows.len()
}

fn weld(para: &mut String, next: &str, words: &HashSet<String>) {
    let mut rest = next;
    if para.ends_with('*') && rest.starts_with('*') {
        para.pop();
        rest = &rest[1..];
    }
    if !para.ends_with('-') {
        para.push(' ');
        para.push_str(rest);
        return;
    }
    let head = bare(para[..para.len() - 1].rsplit(char::is_whitespace).next().unwrap_or(""));
    let tail = bare(rest.split_whitespace().next().unwrap_or(""));
    if !compound(&head, &tail, words) {
        para.pop();
    }
    para.push_str(rest);
}

fn compound(head: &str, tail: &str, words: &HashSet<String>) -> bool {
    if words.contains(&format!("{head}-{tail}")) {
        return true;
    }
    if words.contains(&format!("{head}{tail}")) {
        return false;
    }
    if tail.contains('-') {
        return true;
    }
    head.chars().count() >= 4 && words.contains(head) && words.contains(tail)
}

fn vocabulary(runs: &[Run]) -> HashSet<String> {
    runs.iter()
        .flat_map(|run| run.text.split_whitespace())
        .map(bare)
        .filter(|word| !word.is_empty())
        .collect()
}

fn bare(token: &str) -> String {
    token.trim_matches(|c: char| !c.is_alphanumeric() && c != '-').to_string()
}

fn median_size(runs: &[Run]) -> f32 {
    if runs.is_empty() {
        return 10.0;
    }
    let mut sizes: Vec<f32> = runs.iter().map(|run| run.size).collect();
    sizes.sort_by(f32::total_cmp);
    sizes[sizes.len() / 2]
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Piece_ {
        y: f32,
        start: f32,
        end: f32,
        text: String,
    }

    fn page(pieces: &[Piece_]) -> String {
        let mut svg =
            String::from("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 600 800\">");
        for piece in pieces {
            let letters = piece.text.chars().count().max(1);
            let step = (piece.end - piece.start) / letters as f32;
            let glyphs = (0..letters)
                .map(|i| format!("{:.3}", piece.start + step * i as f32))
                .collect::<Vec<_>>()
                .join(" ");
            svg.push_str(&format!(
                "<text><tspan x=\"{glyphs}\" y=\"{}\" font-size=\"10\">{}</tspan></text>",
                piece.y, piece.text
            ));
        }
        svg.push_str("</svg>");
        svg
    }

    fn two_column(rows: usize) -> String {
        let mut pieces = Vec::new();
        for i in 0..rows {
            let y = 100.0 + 12.0 * i as f32;
            pieces.push(Piece_ { y, start: 54.0, end: 292.0, text: format!("left {i}") });
            pieces.push(Piece_ { y, start: 305.0, end: 543.0, text: format!("right {i}") });
        }
        page(&pieces)
    }

    fn prose_of(pieces: &[Piece]) -> String {
        pieces
            .iter()
            .filter_map(|piece| match piece {
                Piece::Prose(text) => Some(text.clone()),
                Piece::Drawing(_) => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    #[test]
    fn slabs_a_little_apart_each_settle_into_one_row_and_read_left_to_right_in_it() {
        let drawings: Vec<Rect> = (0..30).map(|k| Rect { x: (30 - k) as f32, y: 4.0 * k as f32, w: 1.0, h: 1.0 }).collect();
        let order: Vec<f32> = stack(&[], &drawings, 10.0)
            .iter()
            .map(|slab| match slab {
                Slab::Art(rect) => rect.y,
                Slab::Text(_) => f32::NAN,
            })
            .collect();
        let rows: Vec<f32> = (0..15).flat_map(|row| [8.0 * row as f32 + 4.0, 8.0 * row as f32]).collect();
        assert_eq!(order, rows);
    }

    #[test]
    fn a_page_without_a_frame_is_left_alone() {
        let svg = two_column(12).replacen(" viewBox=\"0 0 600 800\"", "", 1);
        assert!(read(&svg, &[]).is_empty());
    }

    #[test]
    fn too_little_text_is_left_alone() {
        let svg = page(&[Piece_ { y: 10.0, start: 54.0, end: 100.0, text: "a caption".into() }]);
        assert!(read(&svg, &[]).is_empty());
    }

    #[test]
    fn a_page_the_drawings_cover_is_left_alone() {
        let svg = two_column(12);
        let all = Rect { x: 0.0, y: 0.0, w: 600.0, h: 700.0 };
        assert!(read(&svg, &[all]).is_empty());
    }

    #[test]
    fn text_is_read_once_not_once_per_nesting_level() {
        let svg = page(&[Piece_ { y: 10.0, start: 54.0, end: 100.0, text: "hello there".into() }]);
        let runs = collect(&svg).expect("runs");
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].text, "hello there");
    }

    #[test]
    fn a_column_is_read_to_its_foot_before_the_next_one_starts() {
        let md = prose_of(&read(&two_column(12), &[]));
        let last_left = md.find("left 11").expect("the foot of the left column");
        let first_right = md.find("right 0").expect("the head of the right column");
        assert!(last_left < first_right, "{md}");
    }

    #[test]
    fn a_headline_across_the_gutter_reads_before_the_columns_below_it() {
        let headline = "<text><tspan x=\"54.000 200.000 400.000\" y=\"88\" font-size=\"10\">a headline</tspan></text>";
        let svg = two_column(12).replacen("<text>", &format!("{headline}<text>"), 1);
        assert!(prose_of(&read(&svg, &[])).starts_with("a headline"));
    }

    #[test]
    fn a_drawing_holds_its_place_in_the_column_it_sits_in() {
        let figure = Rect { x: 54.0, y: 90.0, w: 200.0, h: 60.0 };
        let pieces = read(&two_column(16), &[figure]);
        assert_eq!(pieces.first(), Some(&Piece::Drawing(figure)), "{pieces:?}");
        let md = prose_of(&pieces);
        assert!(!md.contains("left 0"), "text under the drawing stayed with it: {md}");
        assert!(md.contains("left 15") && md.contains("right 0"), "{md}");
    }

    #[test]
    fn a_superscript_settles_between_the_glyphs_it_rides_over() {
        let mut svg =
            String::from("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 600 800\">");
        for step in 0..24 {
            let y = 100 + step * 12;
            svg.push_str(&format!(
                "<text><tspan x=\"54\" y=\"{y}\" font-size=\"10\">m</tspan></text>\
                 <text><tspan x=\"60\" y=\"{}\" font-size=\"6\">\u{2032}</tspan></text>\
                 <text><tspan x=\"66 72 78\" y=\"{y}\" font-size=\"10\"> m 2</tspan></text>",
                y - 3
            ));
        }
        svg.push_str("</svg>");
        assert!(prose_of(&read(&svg, &[])).starts_with("m\u{2032} m 2"));
    }

    #[test]
    fn a_hyphen_the_page_uses_elsewhere_survives_the_line_break() {
        let words: HashSet<String> = ["spin-split".to_string()].into_iter().collect();
        let mut para = String::from("bands are spin-");
        weld(&mut para, "split in this compound", &words);
        assert_eq!(para, "bands are spin-split in this compound");
    }

    #[test]
    fn a_hyphen_the_page_never_uses_came_from_the_typesetter() {
        let words: HashSet<String> = ["identification".to_string()].into_iter().collect();
        let mut para = String::from("the identi-");
        weld(&mut para, "fication of compounds", &words);
        assert_eq!(para, "the identification of compounds");
    }

    #[test]
    fn a_hyphen_before_a_hyphenated_tail_holds_the_compound_together() {
        let words: HashSet<String> = ["state".to_string()].into_iter().collect();
        let mut para = String::from("the state-");
        weld(&mut para, "of-the-art analyses", &words);
        assert_eq!(para, "the state-of-the-art analyses");
    }

    #[test]
    fn a_hyphen_between_two_words_the_page_uses_alone_is_a_compound() {
        let words: HashSet<String> = ["spin".to_string(), "split".to_string()].into_iter().collect();
        let mut para = String::from("bands that are spin-");
        weld(&mut para, "split here", &words);
        assert_eq!(para, "bands that are spin-split here");
    }

    #[test]
    fn a_short_stem_never_holds_a_hyphen() {
        let words: HashSet<String> = ["in".to_string(), "teresting".to_string()].into_iter().collect();
        let mut para = String::from("this is in-");
        weld(&mut para, "teresting work", &words);
        assert_eq!(para, "this is interesting work");
    }

    #[test]
    fn emphasis_reaches_across_the_line_it_broke_on() {
        let words: HashSet<String> = ["theory".to_string()].into_iter().collect();
        let mut para = String::from("*the mathematical the-*");
        weld(&mut para, "*ory of symmetry*", &words);
        assert_eq!(para, "*the mathematical theory of symmetry*");
    }

    fn row(text: &str, start: f32, end: f32) -> Row {
        Row { text: text.into(), start, end, art: None }
    }

    #[test]
    fn ragged_rows_keep_their_own_lines() {
        let rows = vec![
            row("one", 54.0, 100.0),
            row("two", 54.0, 300.0),
            row("three", 54.0, 180.0),
            row("four", 54.0, 240.0),
        ];
        assert_eq!(
            paragraphs(&rows, 10.0, &HashSet::new()),
            vec![Piece::Prose("one\ntwo\nthree\nfour".into())]
        );
    }

    #[test]
    fn a_short_row_ends_the_paragraph_it_closes() {
        let rows = vec![
            row("one", 54.0, 300.0),
            row("two", 54.0, 300.0),
            row("three.", 54.0, 120.0),
            row("four", 54.0, 300.0),
            row("five", 54.0, 300.0),
        ];
        assert_eq!(
            paragraphs(&rows, 10.0, &HashSet::new()),
            vec![Piece::Prose("one two three.\n\nfour five".into())]
        );
    }

    #[test]
    fn a_hanging_indent_opens_an_entry_at_every_return_to_the_margin() {
        let rows = vec![
            row("[1] first", 54.0, 300.0),
            row("entry runs on", 68.0, 300.0),
            row("and on", 68.0, 300.0),
            row("[2] second", 54.0, 300.0),
            row("entry runs on", 68.0, 300.0),
            row("and on", 68.0, 300.0),
        ];
        assert_eq!(
            paragraphs(&rows, 10.0, &HashSet::new()),
            vec![Piece::Prose("[1] first entry runs on and on\n\n[2] second entry runs on and on".into())]
        );
    }

    #[test]
    fn an_indented_first_line_opens_a_paragraph() {
        let rows = vec![
            row("first line", 68.0, 300.0),
            row("carries on", 54.0, 300.0),
            row("and on", 54.0, 300.0),
            row("a fresh start", 68.0, 300.0),
            row("carries on", 54.0, 300.0),
            row("and on", 54.0, 300.0),
        ];
        assert_eq!(
            paragraphs(&rows, 10.0, &HashSet::new()),
            vec![Piece::Prose("first line carries on and on\n\na fresh start carries on and on".into())]
        );
    }

    #[test]
    fn a_drawing_breaks_the_prose_around_it_in_two() {
        let art = Rect { x: 54.0, y: 200.0, w: 100.0, h: 50.0 };
        let rows = vec![
            row("one", 54.0, 300.0),
            row("two.", 54.0, 120.0),
            Row { text: String::new(), start: 54.0, end: 154.0, art: Some(art) },
            row("three", 54.0, 300.0),
            row("four", 54.0, 300.0),
        ];
        assert_eq!(
            paragraphs(&rows, 10.0, &HashSet::new()),
            vec![
                Piece::Prose("one two.".into()),
                Piece::Drawing(art),
                Piece::Prose("three four".into()),
            ]
        );
    }

    #[test]
    fn a_subscript_joins_the_line_it_sits_under_not_the_nearer_one_across_the_gutter() {
        let runs = vec![
            Run { x: vec![54.0, 200.0], y: 100.0, size: 10.0, italic: false, text: "left line".into() },
            Run { x: vec![205.0], y: 102.6, size: 6.0, italic: false, text: "k".into() },
            Run { x: vec![320.0, 500.0], y: 104.0, size: 10.0, italic: false, text: "right line".into() },
        ];
        let rows = rows_of(&runs, 10.0);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows[0].contains(&1), "the subscript crossed the gutter: {rows:?}");
    }

    #[test]
    fn only_words_take_emphasis_not_single_letter_maths() {
        let word = Run { x: vec![1.0], y: 1.0, size: 10.0, italic: true, text: " ab-initio ".into() };
        let symbol = Run { x: vec![1.0], y: 1.0, size: 10.0, italic: true, text: " m ".into() };
        assert_eq!(emphasis(&word), " *ab-initio* ");
        assert_eq!(emphasis(&symbol), " m ");
    }

    #[test]
    fn an_accent_leaves_its_word_space_behind() {
        let mut runs = vec![
            Run { x: vec![54.0], y: 100.0, size: 10.0, italic: false, text: "L.".into() },
            Run { x: vec![62.0], y: 96.0, size: 10.0, italic: false, text: " \u{02C7}".into() },
            Run { x: vec![62.0, 68.0], y: 100.0, size: 10.0, italic: false, text: "Smejkal".into() },
        ];
        settle_accents(&mut runs);
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[1].text, " ");
        assert_eq!(glyphs::normalise(&runs[2].text), "\u{160}mejkal");
    }
}
