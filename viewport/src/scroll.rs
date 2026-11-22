use std::collections::VecDeque;
use std::time::{Duration, Instant};

use iced_wgpu::core::mouse::ScrollDelta;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rung {
    Line,
    Paragraph,
    Heading,
    Function,
    Class,
}

const SPEED_WINDOW: Duration = Duration::from_millis(300);
const SPEED_PER_STRIDE_LINE: f32 = 12.0;
const MOST_STRIDE: u32 = 8;
const SURGE_SPEED: f32 = MOST_STRIDE as f32 * SPEED_PER_STRIDE_LINE;
const SURGE_DOUBLING: Duration = Duration::from_millis(400);
const SURGE_MOST_DOUBLINGS: u32 = 2;

const FUNCTION_WORDS: [&str; 3] = ["fn ", "def ", "function "];
const CLASS_WORDS: [&str; 9] = ["struct ", "Struct ", "enum ", "trait ", "impl ", "impl<", "class ", "mod ", "interface "];
const DEFINITION_PREFIXES: [&str; 8] = ["pub(crate) ", "pub(super) ", "pub ", "export ", "async ", "const ", "unsafe ", "static "];

pub fn rank_lines(text: &str) -> Vec<Rung> {
    let mut previous_blank = true;
    text.split('\n')
        .map(|line| {
            let blank = line.trim().is_empty();
            let rung = line_rung(line, previous_blank && !blank);
            previous_blank = blank;
            rung
        })
        .collect()
}

fn line_rung(line: &str, opens_paragraph: bool) -> Rung {
    let trimmed = line.trim_start();
    let definition = strip_definition_prefixes(trimmed);
    if CLASS_WORDS.iter().any(|word| definition.starts_with(word)) {
        return Rung::Class;
    }
    if FUNCTION_WORDS.iter().any(|word| definition.starts_with(word)) {
        return Rung::Function;
    }
    if crate::syntax::heading_level(trimmed).is_some() {
        return Rung::Heading;
    }
    match opens_paragraph {
        true => Rung::Paragraph,
        false => Rung::Line,
    }
}

fn strip_definition_prefixes(mut rest: &str) -> &str {
    while let Some(stripped) = DEFINITION_PREFIXES.iter().find_map(|prefix| rest.strip_prefix(prefix)) {
        rest = stripped;
    }
    rest
}

pub fn notches(delta: ScrollDelta, line_h: f32) -> f32 {
    match delta {
        ScrollDelta::Lines { y, .. } => -y,
        ScrollDelta::Pixels { y, .. } => -y / line_h,
    }
}

pub fn stride(speed: f32, doublings: u32) -> u32 {
    let lines = (speed / SPEED_PER_STRIDE_LINE).floor().clamp(1.0, MOST_STRIDE as f32) as u32;
    lines << doublings
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    pub stride: u32,
    pub count: u32,
    pub down: bool,
}

#[derive(Debug, Default)]
pub struct Wheel {
    recent: VecDeque<(Instant, f32)>,
    carry: f32,
    down: bool,
    surge_from: Option<Instant>,
}

impl Wheel {
    pub fn turn(&mut self, notches: f32, at: Instant) -> Option<Step> {
        if notches == 0.0 {
            return None;
        }
        let down = notches > 0.0;
        let paused = self.recent.back().is_none_or(|(last, _)| at.duration_since(*last) > SPEED_WINDOW);
        if paused || down != self.down {
            *self = Wheel { down, ..Wheel::default() };
        }
        let speed = self.speed_after(notches.abs(), at);
        let doublings = self.surge_doublings(speed, at);
        let stride = stride(speed, doublings);
        self.carry += notches.abs() * (1 << doublings) as f32;
        let count = (self.carry / stride as f32).floor();
        if count < 1.0 {
            return None;
        }
        self.carry -= count * stride as f32;
        Some(Step { stride, count: count as u32, down })
    }

    fn speed_after(&mut self, amount: f32, at: Instant) -> f32 {
        self.recent.push_back((at, amount));
        while self.recent.front().is_some_and(|(when, _)| at.duration_since(*when) > SPEED_WINDOW) {
            self.recent.pop_front();
        }
        self.recent.iter().map(|(_, amount)| amount).sum::<f32>() / SPEED_WINDOW.as_secs_f32()
    }

    fn surge_doublings(&mut self, speed: f32, at: Instant) -> u32 {
        if speed < SURGE_SPEED {
            self.surge_from = None;
            return 0;
        }
        let from = *self.surge_from.get_or_insert(at);
        ((at.duration_since(from).as_secs_f32() / SURGE_DOUBLING.as_secs_f32()) as u32).min(SURGE_MOST_DOUBLINGS)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineSpan {
    pub top: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DocMap {
    pub lines: Vec<LineSpan>,
    pub offset: f32,
    pub view: f32,
    pub inset: f32,
    pub max: f32,
    pub line_h: f32,
}

impl DocMap {
    pub fn clamp(&self, offset: f32) -> f32 {
        offset.clamp(0.0, self.max.max(0.0))
    }

    pub fn screen_y(&self, line: usize) -> Option<f32> {
        self.lines.get(line).map(|span| span.top - self.offset)
    }

    pub fn reveal(&self, line: usize, y: f32) -> Option<f32> {
        self.lines.get(line).map(|span| self.clamp(span.top - y))
    }

    pub fn rows(&self) -> usize {
        ((self.view - self.inset) / self.line_h).floor().max(1.0) as usize
    }

    pub fn third_y(&self) -> f32 {
        self.inset + (self.rows().div_ceil(3) - 1) as f32 * self.line_h
    }

    pub fn shows_whole(&self, line: usize, y: f32) -> bool {
        self.lines.get(line).is_some_and(|span| y >= self.inset && y + span.height <= self.view)
    }

    pub fn stepped(&self, step: Step, ranks: &[Rung]) -> f32 {
        let mut offset = self.offset;
        for _ in 0..step.count {
            let next = self.stride_from(offset, step.stride, ranks, step.down);
            if next == offset {
                break;
            }
            offset = next;
        }
        offset
    }

    fn stride_from(&self, offset: f32, stride: u32, ranks: &[Rung], down: bool) -> f32 {
        let mut landings: Vec<(f32, Option<Rung>)> = Vec::new();
        let mut at = offset;
        for _ in 0..stride {
            let next = self.clamp(self.line_step(at, down));
            if next == at {
                break;
            }
            at = next;
            landings.push((at, self.rank_at(at, ranks)));
        }
        let back_half = &landings[landings.len() / 2..];
        back_half
            .iter()
            .enumerate()
            .max_by_key(|(order, (_, rank))| (*rank, *order))
            .map_or(offset, |(_, (landing, _))| *landing)
    }

    fn line_step(&self, offset: f32, down: bool) -> f32 {
        let at = offset + self.inset;
        let tops = self.lines.iter().map(|span| span.top);
        let target = match down {
            true => tops.filter(|top| *top > at + 0.5).reduce(f32::min).map_or(at + self.line_h, |top| top.min(at + self.line_h)),
            false => tops.filter(|top| *top < at - 0.5).reduce(f32::max).map_or(at - self.line_h, |top| top.max(at - self.line_h)),
        };
        target - self.inset
    }

    fn rank_at(&self, offset: f32, ranks: &[Rung]) -> Option<Rung> {
        let at = offset + self.inset;
        self.lines
            .iter()
            .zip(ranks)
            .filter(|(span, _)| (span.top - at).abs() <= 0.5)
            .map(|(_, rank)| *rank)
            .max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        match got == wanted {
            true => Ok(()),
            false => Err(format!("{what}: got {got:?}, wanted {wanted:?}")),
        }
    }

    fn even_map(lines: usize, line_h: f32, view: f32, offset: f32) -> DocMap {
        let spans: Vec<LineSpan> = (0..lines).map(|i| LineSpan { top: 38.0 + i as f32 * line_h, height: line_h }).collect();
        let end = 38.0 + lines as f32 * line_h;
        DocMap { lines: spans, offset, view, inset: 38.0, max: (end - view).max(0.0), line_h }
    }

    mod ranking {
        use super::*;

        #[test]
        fn each_line_takes_the_highest_rung_it_starts() {
            is(
                rank_lines("# Notes\nfirst\nsecond\n\nthird\npub fn go() {\n    let x = 1\n}\n\npub(crate) struct Thing {\n2 * 3 = 6"),
                vec![
                    Rung::Heading,
                    Rung::Line,
                    Rung::Line,
                    Rung::Line,
                    Rung::Paragraph,
                    Rung::Function,
                    Rung::Line,
                    Rung::Line,
                    Rung::Line,
                    Rung::Class,
                    Rung::Line,
                ],
                "a heading, a two-line paragraph, a paragraph after a blank, a fn, a struct and a line of arithmetic",
            )
            .expect("every line is ranked by what it opens, and a line inside a paragraph opens nothing");

            is(
                rank_lines("functional\nfnord\n#hashtag\nimplement"),
                vec![Rung::Paragraph, Rung::Line, Rung::Line, Rung::Line],
                "words that only begin like a definition or a heading",
            )
            .expect("a definition word counts only followed by a space, and a heading only with a space after its hashes");
        }
    }

    mod turning {
        use super::*;

        fn turned(gaps_ms: &[u64], notches: f32) -> Vec<Option<Step>> {
            let mut wheel = Wheel::default();
            let start = Instant::now();
            let mut at = start;
            gaps_ms
                .iter()
                .map(|gap| {
                    at += Duration::from_millis(*gap);
                    wheel.turn(notches, at)
                })
                .collect()
        }

        fn every(gap_ms: u64, count: usize) -> Vec<u64> {
            std::iter::once(0).chain(std::iter::repeat_n(gap_ms, count - 1)).collect()
        }

        const LINE: Step = Step { stride: 1, count: 1, down: true };

        #[test]
        fn a_slow_wheel_or_trackpad_steps_one_line_at_a_time() {
            is(turned(&every(100, 6), 1.0), vec![Some(LINE); 6], "six notches a tenth of a second apart")
                .expect("a wheel turned ten notches a second moves a line a notch");

            is(
                turned(&every(8, 48), 0.125).into_iter().flatten().collect::<Vec<Step>>(),
                vec![LINE; 6],
                "48 trackpad deltas of an eighth of a line, 8 ms apart",
            )
            .expect("a trackpad moving about 16 lines a second moves a line at a time");

            is(turned(&every(20, 16), 1.0)[15], Some(Step { stride: 4, count: 1, down: true }), "16 notches 20 ms apart")
                .expect("the same wheel turned fifty notches a second moves four lines a step");
        }

        #[test]
        fn turning_back_starts_again_from_lines() {
            let start = Instant::now();
            let after_run = |notches: f32| {
                let mut wheel = Wheel::default();
                for i in 0..10 {
                    wheel.turn(1.0, start + Duration::from_millis(i * 20));
                }
                wheel.turn(notches, start + Duration::from_millis(200))
            };
            is(
                (after_run(-1.0), after_run(1.0)),
                (Some(Step { stride: 1, count: 1, down: false }), None),
                "ten notches down 20 ms apart, then one notch up, or one more down",
            )
            .expect("the turn up is a line step, while one more notch down is still gathering a three-line stride");
        }

        #[test]
        fn a_held_surge_doubles_its_strides() {
            let mut wheel = Wheel::default();
            let start = Instant::now();
            let steps: Vec<Option<Step>> =
                (0..60).map(|i| wheel.turn(4.0, start + Duration::from_millis(i * 20))).collect();
            is(
                (steps[0], steps[8], steps[30], steps[50]),
                (
                    Some(Step { stride: 1, count: 4, down: true }),
                    Some(Step { stride: 8, count: 1, down: true }),
                    Some(Step { stride: 16, count: 1, down: true }),
                    Some(Step { stride: 32, count: 1, down: true }),
                ),
                "four notches every 20 ms: the first, the ninth, and 460 and 860 ms into the surge that begins at the eighth",
            )
            .expect("the stride grows with speed to eight lines, then doubles for each 400 ms the surge is held, twice at most");

            is(
                wheel.turn(4.0, start + Duration::from_millis(59 * 20 + 301)),
                Some(Step { stride: 1, count: 4, down: true }),
                "the same wheel after a pause just past the window",
            )
            .expect("the surge ends at once: no doublings carry over");
        }

        #[test]
        fn a_trackpad_adds_up_to_whole_steps() {
            is(
                turned(&[0, 8, 8, 8], 0.3),
                vec![None, None, None, Some(LINE)],
                "four small trackpad deltas of three tenths of a line, 8 ms apart",
            )
            .expect("a step is taken only once a whole line of travel has added up");
        }
    }

    mod placing {
        use super::*;

        #[test]
        fn the_top_third_is_the_row_a_third_of_the_way_down_rounded_up() {
            let map = even_map(200, 20.0, 638.0, 0.0);
            is((map.rows(), map.third_y()), (30, 38.0 + 9.0 * 20.0), "30 rows of 20 under a 38 inset")
                .expect("30 rows over 3 is row 10, so the line sits 9 rows below the first");

            let taller = even_map(200, 20.0, 678.0, 0.0);
            is((taller.rows(), taller.third_y()), (32, 38.0 + 10.0 * 20.0), "32 rows")
                .expect("32 over 3 rounds up to row 11");
        }

        #[test]
        fn a_line_near_the_end_rises_only_as_far_as_the_document_allows() {
            let map = even_map(100, 20.0, 638.0, 0.0);
            let third = map.third_y();
            is(map.reveal(50, third), Some(38.0 + 50.0 * 20.0 - third), "line 50 of 100")
                .expect("a line in the middle lands exactly on the third");
            is(map.reveal(98, third), Some(map.max), "line 98 of 100")
                .expect("a line near the end stops where the document's end meets the bottom of the view");
            is(map.reveal(2, third), Some(0.0), "line 2 of 100")
                .expect("a line near the start cannot be pulled down past the top");
        }

        #[test]
        fn a_line_step_moves_one_line_and_never_more() {
            let mut map = even_map(10, 20.0, 100.0, 0.0);
            for span in &mut map.lines[4..] {
                span.top += 480.0;
            }
            map.max += 480.0;
            let ranks = vec![Rung::Line; 10];
            let step = |offset: f32| DocMap { offset, ..map.clone() }.stepped(Step { stride: 1, count: 1, down: true }, &ranks);
            is((step(0.0), step(60.0), step(80.0)), (20.0, 80.0, 100.0), "line steps from the top, before and inside tall output after line 3")
                .expect("a line step goes to the next line, and through tall output a line height at a time");
        }

        fn with_table() -> (DocMap, Vec<Rung>) {
            let rows: Vec<String> = (0..9).map(|i| format!("| {i} | {i} |")).collect();
            let prose: Vec<String> = (0..40).map(|i| format!("line {i}")).collect();
            let text = format!("a\nb\nc\nd\ne\n\n| x | y |\n{}\n\n{}", rows.join("\n"), prose.join("\n"));
            let ranks = rank_lines(&text);
            let mut lines: Vec<LineSpan> = (0..6).map(|i| LineSpan { top: 38.0 + i as f32 * 20.0, height: 20.0 }).collect();
            lines.push(LineSpan { top: 158.0, height: 280.0 });
            lines.extend((0..9).map(|_| LineSpan { top: 158.0, height: 0.0 }));
            lines.extend((0..41).map(|i| LineSpan { top: 438.0 + i as f32 * 20.0, height: 20.0 }));
            let end = 438.0 + 41.0 * 20.0;
            (DocMap { lines, offset: 120.0, view: 300.0, inset: 38.0, max: end - 300.0, line_h: 20.0 }, ranks)
        }

        #[test]
        fn over_a_table_a_slow_step_moves_a_line_and_a_fast_one_moves_its_stride() {
            let (map, ranks) = with_table();
            is((ranks[6], ranks[7], ranks[17]), (Rung::Paragraph, Rung::Line, Rung::Paragraph), "the table's ranks")
                .expect("the table opens a paragraph and the prose after it opens the next");
            let at = |speed: f32| map.stepped(Step { stride: stride(speed, 0), count: 1, down: true }, &ranks);
            is(
                (at(10.0), at(60.0)),
                (140.0, 220.0),
                "a table 280 high under the top of the view, stepped at 10 and at 60 lines a second",
            )
            .expect("slow moves one line into the table and fast moves five, where the table's end is at 400");
        }

        #[test]
        fn a_long_stride_settles_on_the_highest_line_in_its_back_half() {
            let map = even_map(40, 20.0, 200.0, 0.0);
            let mut ranks = vec![Rung::Line; 40];
            ranks[2] = Rung::Heading;
            ranks[5] = Rung::Paragraph;
            ranks[10] = Rung::Heading;
            ranks[11] = Rung::Paragraph;
            let six = Step { stride: 6, count: 1, down: true };
            is(
                (map.stepped(six, &ranks), DocMap { offset: 100.0, ..map.clone() }.stepped(six, &ranks)),
                (100.0, 200.0),
                "six-line strides from line 0 and from line 5",
            )
            .expect("the first passes the heading on line 2 and settles on the paragraph on line 5; the second settles on the heading on line 10 before the paragraph on 11");
        }
    }
}
