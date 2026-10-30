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

const RUNGS: [Rung; 5] = [Rung::Line, Rung::Paragraph, Rung::Heading, Rung::Function, Rung::Class];

const RUNG_SPEEDS: [f32; 4] = [12.0, 24.0, 40.0, 60.0];
const SURGE_SPEED: f32 = 90.0;
const SPEED_WINDOW: Duration = Duration::from_millis(150);
const SURGE_DOUBLING: Duration = Duration::from_millis(300);
const SURGE_MOST_DOUBLINGS: u32 = 10;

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

pub fn ladder(ranks: &[Rung]) -> Vec<Rung> {
    RUNGS.into_iter().filter(|rung| *rung == Rung::Line || ranks.contains(rung)).collect()
}

pub fn notches(delta: ScrollDelta, line_h: f32) -> f32 {
    match delta {
        ScrollDelta::Lines { y, .. } => -y,
        ScrollDelta::Pixels { y, .. } => -y / line_h,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step {
    pub level: usize,
    pub count: u32,
    pub down: bool,
}

impl Step {
    pub fn rung(self, ladder: &[Rung]) -> Rung {
        ladder[self.level.min(ladder.len() - 1)]
    }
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
        self.recent.push_back((at, notches.abs()));
        while self.recent.front().is_some_and(|(when, _)| at.duration_since(*when) > SPEED_WINDOW) {
            self.recent.pop_front();
        }
        let speed = self.recent.iter().map(|(_, amount)| amount).sum::<f32>() / SPEED_WINDOW.as_secs_f32();
        let level = RUNG_SPEEDS.iter().filter(|threshold| speed >= **threshold).count();
        let surge = match speed >= SURGE_SPEED {
            true => Some(*self.surge_from.get_or_insert(at)),
            false => {
                self.surge_from = None;
                None
            }
        };
        self.carry += notches.abs();
        let whole = self.carry.floor();
        self.carry -= whole;
        if whole < 1.0 {
            return None;
        }
        let doublings = surge
            .map(|from| (at.duration_since(from).as_secs_f32() / SURGE_DOUBLING.as_secs_f32()) as u32)
            .unwrap_or(0)
            .min(SURGE_MOST_DOUBLINGS);
        Some(Step { level, count: whole as u32 * (1 << doublings), down })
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
        let rung = step.rung(&ladder(ranks));
        let mut offset = self.offset;
        for _ in 0..step.count {
            let next = self.clamp(self.one_step(offset, rung, ranks, step.down));
            if next == offset {
                break;
            }
            offset = next;
        }
        offset
    }

    fn one_step(&self, offset: f32, rung: Rung, ranks: &[Rung], down: bool) -> f32 {
        let at = offset + self.inset;
        let starts = |line: usize| ranks.get(line).is_some_and(|rank| *rank >= rung);
        let tops = self.lines.iter().enumerate().filter(|(line, _)| starts(*line)).map(|(_, span)| span.top);
        let boundary = match down {
            true => tops.filter(|top| *top > at + 0.5).reduce(f32::min),
            false => tops.filter(|top| *top < at - 0.5).reduce(f32::max),
        };
        let target = match (rung, down, boundary) {
            (Rung::Line, true, Some(top)) => top.min(at + self.line_h),
            (Rung::Line, true, None) => at + self.line_h,
            (Rung::Line, false, Some(top)) => top.max(at - self.line_h),
            (Rung::Line, false, None) => at - self.line_h,
            (_, true, Some(top)) | (_, false, Some(top)) => top,
            (_, true, None) => self.max + self.inset,
            (_, false, None) => self.inset,
        };
        target - self.inset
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

        #[test]
        fn a_document_climbs_only_the_rungs_it_has() {
            is(ladder(&rank_lines("# A\ntext\n\nmore")), vec![Rung::Line, Rung::Paragraph, Rung::Heading], "a note")
                .expect("a note has no functions or classes to step by");
            is(
                ladder(&rank_lines("struct A {}\nfn b() {}")),
                vec![Rung::Line, Rung::Function, Rung::Class],
                "code with no headings and no blank lines",
            )
            .expect("code has functions and classes but no headings");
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

        #[test]
        fn a_slow_wheel_steps_one_line_a_notch() {
            is(
                turned(&[0, 250, 250], 1.0),
                vec![Some(Step { level: 0, count: 1, down: true }); 3],
                "three notches a quarter second apart",
            )
            .expect("a notch at a time is a line at a time");

            is(
                turned(&[0, 20, 20], 1.0)[2],
                Some(Step { level: 1, count: 1, down: true }),
                "three notches 20 ms apart",
            )
            .expect("the same notches turned fast step by paragraphs instead");
        }

        #[test]
        fn a_pause_drops_straight_back_to_lines() {
            is(
                turned(&[0, 20, 20, 20, 20, 151], 1.0)[5],
                Some(Step { level: 0, count: 1, down: true }),
                "a fast run of notches, then one after a pause just past the window",
            )
            .expect("nothing decays: the first notch after the pause is a line step");

            is(
                turned(&[0, 20, 20, 20, 20, 140], 1.0)[5],
                Some(Step { level: 1, count: 1, down: true }),
                "the same run with the last notch inside the window",
            )
            .expect("inside the window the run still counts toward the speed");
        }

        #[test]
        fn turning_back_starts_again_from_lines() {
            let mut wheel = Wheel::default();
            let start = Instant::now();
            for i in 0..4 {
                wheel.turn(1.0, start + Duration::from_millis(i * 20));
            }
            is(
                wheel.turn(-1.0, start + Duration::from_millis(80)),
                Some(Step { level: 0, count: 1, down: false }),
                "a fast run down, then one notch up",
            )
            .expect("the turn up does not inherit the speed of the run down");
        }

        #[test]
        fn a_held_surge_doubles_its_steps() {
            let mut wheel = Wheel::default();
            let start = Instant::now();
            let steps: Vec<Option<Step>> =
                (0..40).map(|i| wheel.turn(4.0, start + Duration::from_millis(i * 20))).collect();
            is(
                (steps[0], steps[17], steps[18], steps[33]),
                (
                    Some(Step { level: 2, count: 4, down: true }),
                    Some(Step { level: 4, count: 4, down: true }),
                    Some(Step { level: 4, count: 8, down: true }),
                    Some(Step { level: 4, count: 16, down: true }),
                ),
                "four notches every 20 ms: the first, and 280, 300 and 600 ms into the surge that begins at the fourth",
            )
            .expect("the surge holds its count for its first doubling period, then each period held doubles it");

            is(
                wheel.turn(4.0, start + Duration::from_millis(39 * 20 + 151)),
                Some(Step { level: 2, count: 4, down: true }),
                "the same wheel after a pause just past the window",
            )
            .expect("the surge ends at once: no doublings carry over");
        }

        #[test]
        fn a_trackpad_adds_up_to_whole_steps() {
            is(
                turned(&[0, 8, 8, 8], 0.3),
                vec![None, None, None, Some(Step { level: 0, count: 1, down: true })],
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
            let step = |offset: f32| DocMap { offset, ..map.clone() }.stepped(Step { level: 0, count: 1, down: true }, &ranks);
            is((step(0.0), step(60.0), step(80.0)), (20.0, 80.0, 100.0), "line steps from the top, before and inside tall output after line 3")
                .expect("a line step goes to the next line, and through tall output a line height at a time");
        }

        #[test]
        fn a_coarse_step_lands_on_the_next_line_of_its_rung_or_higher() {
            let map = even_map(40, 20.0, 200.0, 0.0);
            let mut ranks = vec![Rung::Line; 40];
            ranks[5] = Rung::Paragraph;
            ranks[12] = Rung::Heading;
            ranks[20] = Rung::Paragraph;
            ranks[30] = Rung::Heading;
            let heading = Step { level: 2, count: 1, down: true };
            let paragraph = Step { level: 1, count: 2, down: true };
            is(
                (map.stepped(heading, &ranks), map.stepped(paragraph, &ranks)),
                (12.0 * 20.0, 12.0 * 20.0),
                "a heading step, and two paragraph steps, from the top",
            )
            .expect("a heading step passes the paragraph at 5, and a paragraph step stops at the heading as a paragraph");

            let back = DocMap { offset: 29.0 * 20.0, ..map.clone() };
            is(back.stepped(Step { level: 2, count: 1, down: false }, &ranks), 12.0 * 20.0, "a heading step up from line 29")
                .expect("stepping up lands on the heading above");
        }

        #[test]
        fn a_step_past_the_rungs_a_document_has_uses_its_highest() {
            let map = even_map(40, 20.0, 200.0, 0.0);
            let mut ranks = vec![Rung::Line; 40];
            ranks[10] = Rung::Heading;
            ranks[25] = Rung::Heading;
            is(
                map.stepped(Step { level: 4, count: 1, down: true }, &ranks),
                10.0 * 20.0,
                "a class-speed step in a note with headings only",
            )
            .expect("the step goes by the highest rung the note has, its headings, rather than to the end");
        }
    }
}
