mod columns;
mod glyphs;

use columns::{Band, Span};
use std::collections::HashSet;
use std::ops::Range;

const SVG_NS: &str = "http://www.w3.org/2000/svg";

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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Makeup {
    pub runs: usize,
    pub paths: usize,
    pub images: usize,
}

impl Makeup {
    pub fn is_prose(&self) -> bool {
        self.runs >= 20 && self.images == 0 && self.paths * 10 <= self.runs
    }
}

pub fn makeup(svg: &str) -> Makeup {
    let Ok(doc) = roxmltree::Document::parse(svg) else {
        return Makeup { runs: 0, paths: 0, images: 0 };
    };
    let count = |tag: &str| {
        doc.descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == tag && n.tag_name().namespace() == Some(SVG_NS))
            .count()
    };
    Makeup { runs: count("tspan").max(count("text")), paths: count("path"), images: count("image") }
}

pub fn to_markdown(svg: &str) -> Option<String> {
    if !makeup(svg).is_prose() {
        return None;
    }
    let mut runs = collect(svg)?;
    if runs.len() < 2 {
        return None;
    }
    settle_accents(&mut runs);
    for run in &mut runs {
        run.text = glyphs::normalise(&run.text);
    }
    Some(assemble(&runs)).filter(|md| !md.is_empty())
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

fn assemble(runs: &[Run]) -> String {
    let body = median_size(runs);
    let rows = fold_scripts(runs, &rows_of(runs), body);
    let spans: Vec<Vec<Span>> = rows.iter().map(|row| row.iter().map(|&i| runs[i].span()).collect()).collect();
    let words = vocabulary(runs);

    let cut = columns::gutter(&spans, body);
    let bands = match cut {
        Some(at) => columns::bands(&spans, at, body),
        None => vec![Band { rows: 0..rows.len(), split: false }],
    };

    let mut lanes: Vec<Vec<Row>> = Vec::new();
    for band in bands {
        match cut.filter(|_| band.split) {
            Some(at) => {
                lanes.push(lane(runs, &rows, &band.rows, |run| run.start() < at));
                lanes.push(lane(runs, &rows, &band.rows, |run| run.start() >= at));
            }
            None => lanes.push(lane(runs, &rows, &band.rows, |_| true)),
        }
    }

    lanes
        .iter()
        .filter(|lane| !lane.is_empty())
        .map(|lane| paragraphs(lane, body, &words))
        .filter(|block| !block.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn fold_scripts(runs: &[Run], rows: &[Vec<usize>], body: f32) -> Vec<Vec<usize>> {
    let baseline = |row: &Vec<usize>| runs[row[0]].y;
    let script = |row: &Vec<usize>| row.iter().all(|&i| runs[i].size < body * 0.85);
    let reach = body * 0.6;

    let mut host: Vec<usize> = (0..rows.len()).collect();
    for (i, row) in rows.iter().enumerate() {
        if !script(row) {
            continue;
        }
        let near = |j: usize| (baseline(row) - baseline(&rows[j])).abs();
        let above = i.checked_sub(1).filter(|&j| !script(&rows[j]) && near(j) < reach);
        let below = (i + 1 < rows.len()).then_some(i + 1).filter(|&j| !script(&rows[j]) && near(j) < reach);
        host[i] = match (above, below) {
            (Some(up), Some(down)) if near(down) < near(up) => down,
            (Some(up), _) => up,
            (None, Some(down)) => down,
            (None, None) => i,
        };
    }

    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut slot: Vec<Option<usize>> = vec![None; rows.len()];
    for (i, row) in rows.iter().enumerate() {
        match slot[host[i]] {
            Some(taken) => out[taken].extend(row.iter().copied()),
            None => {
                slot[host[i]] = Some(out.len());
                out.push(row.clone());
            }
        }
    }
    for row in &mut out {
        row.sort_by(|&a, &b| runs[a].start().total_cmp(&runs[b].start()));
    }
    out
}

fn rows_of(runs: &[Run]) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..runs.len()).collect();
    order.sort_by(|&a, &b| runs[a].y.total_cmp(&runs[b].y).then(runs[a].start().total_cmp(&runs[b].start())));

    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut baseline = f32::MIN;
    for index in order {
        let run = &runs[index];
        if rows.is_empty() || (run.y - baseline).abs() > run.size * 0.3 {
            rows.push(Vec::new());
            baseline = run.y;
        }
        rows.last_mut().expect("a row").push(index);
    }
    rows
}

fn lane(runs: &[Run], rows: &[Vec<usize>], range: &Range<usize>, keep: impl Fn(&Run) -> bool) -> Vec<Row> {
    let mut out = Vec::new();
    for row in &rows[range.clone()] {
        let mut text = String::new();
        let mut end = f32::MIN;
        for &index in row {
            let run = &runs[index];
            if !keep(run) {
                continue;
            }
            text.push_str(&emphasis(run));
            end = end.max(run.end());
        }
        if text.trim().is_empty() {
            continue;
        }
        let start = row.iter().map(|&i| &runs[i]).filter(|run| keep(run)).fold(f32::MAX, |m, run| m.min(run.start()));
        out.push(Row { text: text.trim().to_string(), start, end });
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

fn paragraphs(rows: &[Row], body: f32, words: &HashSet<String>) -> String {
    let right = rows.iter().fold(f32::MIN, |m, row| m.max(row.end));
    if !justified(rows, right, body) {
        return rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>().join("\n");
    }
    let opener = opener(rows, body);

    let mut blocks: Vec<String> = Vec::new();
    let mut para = String::new();
    for row in rows {
        let opens = opener.is_some_and(|edge| (row.start - edge).abs() <= body * 0.5);
        if opens && !para.is_empty() {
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
    blocks.join("\n\n")
}

fn opener(rows: &[Row], body: f32) -> Option<f32> {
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

fn justified(rows: &[Row], right: f32, body: f32) -> bool {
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
    let broken = format!("{head}-{tail}");
    if !words.contains(&broken) || words.contains(&format!("{head}{tail}")) {
        para.pop();
    }
    para.push_str(rest);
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

    struct Piece {
        y: f32,
        start: f32,
        end: f32,
        text: String,
    }

    fn page(pieces: &[Piece]) -> String {
        let mut svg = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\">");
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
            pieces.push(Piece { y, start: 54.0, end: 292.0, text: format!("left {i}") });
            pieces.push(Piece { y, start: 305.0, end: 543.0, text: format!("right {i}") });
        }
        page(&pieces)
    }

    #[test]
    fn a_drawing_is_left_alone() {
        let figure = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\">{}{}</svg>",
            "<text><tspan x=\"1\" y=\"1\">caption</tspan></text>",
            "<path d=\"M0 0\"/>".repeat(200)
        );
        assert!(to_markdown(&figure).is_none());
    }

    #[test]
    fn a_raster_bearing_svg_is_left_alone() {
        let mut svg = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\"><image href=\"x\"/>");
        for i in 0..40 {
            svg.push_str(&format!("<text><tspan x=\"1\" y=\"{i}\">line</tspan></text>"));
        }
        svg.push_str("</svg>");
        assert!(to_markdown(&svg).is_none());
    }

    #[test]
    fn text_is_read_once_not_once_per_nesting_level() {
        let svg = page(&[Piece { y: 10.0, start: 54.0, end: 100.0, text: "hello there".into() }]);
        let runs = collect(&svg).expect("runs");
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].text, "hello there");
    }

    #[test]
    fn a_column_is_read_to_its_foot_before_the_next_one_starts() {
        let md = to_markdown(&two_column(12)).expect("prose");
        let last_left = md.find("left 11").expect("the foot of the left column");
        let first_right = md.find("right 0").expect("the head of the right column");
        assert!(last_left < first_right, "{md}");
    }

    #[test]
    fn a_headline_across_the_gutter_reads_before_the_columns_below_it() {
        let mut svg = two_column(12);
        let headline = "<text><tspan x=\"54.000 200.000 400.000\" y=\"88\" font-size=\"10\">a headline</tspan></text>";
        svg = svg.replacen("<text>", &format!("{headline}<text>"), 1);
        let md = to_markdown(&svg).expect("prose");
        assert!(md.starts_with("a headline"), "{md}");
    }

    #[test]
    fn a_superscript_settles_between_the_glyphs_it_rides_over() {
        let mut svg = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\">");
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
        let md = to_markdown(&svg).expect("prose");
        assert!(md.starts_with("m\u{2032} m 2"), "{md}");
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

    fn row(text: &str, start: f32, end: f32) -> Row {
        Row { text: text.into(), start, end }
    }

    #[test]
    fn ragged_rows_keep_their_own_lines() {
        let rows = vec![
            row("one", 54.0, 100.0),
            row("two", 54.0, 300.0),
            row("three", 54.0, 180.0),
            row("four", 54.0, 240.0),
        ];
        assert_eq!(paragraphs(&rows, 10.0, &HashSet::new()), "one\ntwo\nthree\nfour");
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
        assert_eq!(paragraphs(&rows, 10.0, &HashSet::new()), "one two three.\n\nfour five");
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
            "[1] first entry runs on and on\n\n[2] second entry runs on and on"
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
            "first line carries on and on\n\na fresh start carries on and on"
        );
    }

    #[test]
    fn emphasis_reaches_across_the_line_it_broke_on() {
        let words: HashSet<String> = ["theory".to_string()].into_iter().collect();
        let mut para = String::from("*the mathematical the-*");
        weld(&mut para, "*ory of symmetry*", &words);
        assert_eq!(para, "*the mathematical theory of symmetry*");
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

    #[test]
    fn only_words_take_emphasis_not_single_letter_maths() {
        let word = Run { x: vec![1.0], y: 1.0, size: 10.0, italic: true, text: " ab-initio ".into() };
        let symbol = Run { x: vec![1.0], y: 1.0, size: 10.0, italic: true, text: " m ".into() };
        assert_eq!(emphasis(&word), " *ab-initio* ");
        assert_eq!(emphasis(&symbol), " m ");
    }

    #[test]
    fn makeup_counts_what_the_drawing_is_made_of() {
        let m = makeup(&two_column(12));
        assert_eq!(m.runs, 24);
        assert_eq!(m.paths, 0);
        assert_eq!(m.images, 0);
        assert!(m.is_prose());
    }
}
