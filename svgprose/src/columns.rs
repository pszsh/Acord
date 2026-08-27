use std::ops::Range;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Span {
    pub start: f32,
    pub end: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Band {
    pub rows: Range<usize>,
    pub split: bool,
}

pub(crate) fn gutter(rows: &[Vec<Span>], body: f32) -> Option<f32> {
    if rows.len() < 8 {
        return None;
    }
    let page_start = rows.iter().flatten().fold(f32::MAX, |m, s| m.min(s.start));
    let page_end = rows.iter().flatten().fold(f32::MIN, |m, s| m.max(s.end));
    let width = page_end - page_start;
    if width <= 0.0 {
        return None;
    }
    let least = (body * 0.5).max(width * 0.01);
    let inner = page_start + width * 0.35..page_start + width * 0.65;

    let mut offers: Vec<f32> = Vec::new();
    for spans in rows {
        let mut sorted = spans.clone();
        sorted.sort_by(|a, b| a.start.total_cmp(&b.start));
        let Some(first) = sorted.first() else {
            continue;
        };
        let mut reach = first.end;
        for span in &sorted[1..] {
            if span.start - reach > least && inner.contains(&((reach + span.start) / 2.0)) {
                offers.push(span.start - 0.5);
            }
            reach = reach.max(span.end);
        }
    }
    offers.sort_by(f32::total_cmp);
    offers.dedup_by(|a, b| (*a - *b).abs() < 0.5);

    let mut best: Option<(f32, isize)> = None;
    for cut in offers {
        let (apart, across) = tally(rows, cut, body * 0.5);
        let score = apart as isize - 3 * across as isize;
        let earned = apart >= 5 && apart * 10 >= rows.len() && across * 10 <= rows.len() && score > 0;
        if earned && best.is_none_or(|(_, held)| score > held) {
            best = Some((cut, score));
        }
    }
    best.map(|(cut, _)| cut)
}

fn tally(rows: &[Vec<Span>], cut: f32, slack: f32) -> (usize, usize) {
    let mut apart = 0;
    let mut across = 0;
    for spans in rows {
        if spans.iter().any(|s| s.start < cut - slack && s.end > cut + slack) {
            across += 1;
        } else if spans.iter().any(|s| s.end <= cut) && spans.iter().any(|s| s.start >= cut) {
            apart += 1;
        }
    }
    (apart, across)
}

pub(crate) fn bands(rows: &[Vec<Span>], cut: f32, body: f32) -> Vec<Band> {
    let slack = body * 0.5;
    let mut out: Vec<Band> = Vec::new();
    for (row, spans) in rows.iter().enumerate() {
        let split = !spans.iter().any(|s| s.start < cut - slack && s.end > cut + slack);
        match out.last_mut() {
            Some(band) if band.split == split => band.rows.end = row + 1,
            _ => out.push(Band { rows: row..row + 1, split }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: f32, end: f32) -> Span {
        Span { start, end }
    }

    fn two_column(rows: usize) -> Vec<Vec<Span>> {
        (0..rows).map(|_| vec![span(54.0, 292.0), span(305.0, 543.0)]).collect()
    }

    #[test]
    fn a_two_column_page_cuts_just_left_of_the_second_column() {
        let cut = gutter(&two_column(12), 10.0).expect("a gutter");
        assert!(cut > 292.0 && cut < 305.0, "{cut}");
    }

    #[test]
    fn a_single_column_page_never_cuts() {
        let rows: Vec<Vec<Span>> = (0..12).map(|_| vec![span(54.0, 543.0)]).collect();
        assert_eq!(gutter(&rows, 10.0), None);
    }

    #[test]
    fn a_word_space_is_not_a_gutter() {
        let rows: Vec<Vec<Span>> = (0..12).map(|_| vec![span(54.0, 200.0), span(203.0, 543.0)]).collect();
        assert_eq!(gutter(&rows, 10.0), None, "3pt is a word space, not a column break");
    }

    #[test]
    fn a_gap_off_centre_is_not_a_gutter() {
        let rows: Vec<Vec<Span>> = (0..12).map(|_| vec![span(54.0, 120.0), span(160.0, 543.0)]).collect();
        assert_eq!(gutter(&rows, 10.0), None, "a table rule sits well left of a page gutter");
    }

    #[test]
    fn a_gutter_needs_more_than_a_couple_of_rows_behind_it() {
        let mut rows = two_column(3);
        rows.extend((0..20).map(|_| vec![span(54.0, 543.0)]));
        assert_eq!(gutter(&rows, 10.0), None);
    }

    #[test]
    fn a_channel_the_rows_keep_crossing_is_not_a_gutter() {
        let mut rows: Vec<Vec<Span>> = (0..12)
            .map(|_| vec![span(54.0, 240.0), span(260.0, 400.0), span(420.0, 543.0)])
            .collect();
        rows.extend((0..12).map(|_| vec![span(54.0, 543.0)]));
        assert_eq!(gutter(&rows, 10.0), None, "a table spreads cells across every candidate channel");
    }

    #[test]
    fn too_little_text_is_never_split() {
        assert_eq!(gutter(&[vec![span(0.0, 10.0), span(500.0, 510.0)]], 10.0), None);
    }

    #[test]
    fn a_straddling_row_stands_apart_from_the_columns_around_it() {
        let mut rows = two_column(4);
        rows.push(vec![span(54.0, 543.0)]);
        rows.extend(two_column(4));
        let found = bands(&rows, 300.0, 10.0);
        assert_eq!(
            found,
            vec![
                Band { rows: 0..4, split: true },
                Band { rows: 4..5, split: false },
                Band { rows: 5..9, split: true },
            ]
        );
    }
}
