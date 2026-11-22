use super::css::{contrast_text, Look, Rgba, DARK_TEXT, LIGHT_TEXT};
use super::image::{image_ref, ImageRef};
use super::inline::{inline_spans, Inline};
use super::*;

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted {
        return Ok(());
    }
    Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
}

fn replaced(markup: &Markup, line: usize) -> Vec<String> {
    markup.lines[line]
        .marks
        .iter()
        .filter_map(|m| match m {
            Mark::Replace { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn texts(pieces: &[Piece]) -> Vec<(String, Role)> {
    pieces.iter().map(|p| (p.text.clone(), p.role)).collect()
}

mod images {
    use super::*;

    #[test]
    fn a_bracket_naming_a_picture_is_the_picture_and_the_parens_are_its_link() {
        is(
            image_ref("![https://f.org/a.mcif?svg](https://f.org/a.mcif)", |_| false),
            Some(ImageRef {
                src: "https://f.org/a.mcif?svg".to_string(),
                link: Some("https://f.org/a.mcif".to_string()),
                alt: "https://f.org/a.mcif?svg".to_string(),
            }),
            "a crystal picture linked to its file's page",
        )
        .expect("a URL in the brackets is the picture");
    }

    #[test]
    fn alt_text_in_the_bracket_leaves_the_parens_as_the_picture() {
        is(
            image_ref("![two magnets](spin/2mag.svg)", |_| false),
            Some(ImageRef { src: "spin/2mag.svg".to_string(), link: None, alt: "two magnets".to_string() }),
            "ordinary markdown, alt text that names no file",
        )
        .expect("words that are not a picture are the alt text");
    }

    #[test]
    fn a_bracket_that_resolves_to_a_file_is_the_picture() {
        is(
            image_ref("![photo](https://elsewhere.org)", |name| name == "photo").map(|r| r.src),
            Some("photo".to_string()),
            "an extensionless name the note's folder holds",
        )
        .expect("a resolving name is the picture, its parens the link");
    }

    #[test]
    fn empty_parens_take_the_picture_from_the_bracket_and_empty_brackets_name_nothing() {
        is(
            (image_ref("      ![spin/2pole.svg]()", |_| false).map(|r| r.src), image_ref("![]()", |_| false)),
            (Some("spin/2pole.svg".to_string()), None),
            "the site's by-name form, indented into a list, and the empty form",
        )
        .expect("`![name]()` is the picture name; `![]()` is nothing");
    }

    #[test]
    fn an_empty_link_is_a_picture_only_when_it_points_at_one() {
        is(
            (image_ref("[](diagram.svg)", |_| false).map(|r| r.src), image_ref("[](notes.md)", |_| false)),
            (Some("diagram.svg".to_string()), None),
            "`[](url)` to a picture and to a page",
        )
        .expect("an empty link promotes to a picture only by its extension");
    }
}

mod scanning {
    use super::*;

    fn italic(line: &str) -> Vec<&str> {
        inline_spans(line, 0)
            .into_iter()
            .filter(|(_, k)| *k == Inline::Italic)
            .map(|(r, _)| &line[r])
            .collect()
    }

    #[test]
    fn a_titled_footnote_s_star_pairs_with_nothing() {
        is(
            (italic("in [^*Spin] theory and an [^*Electric Field]"), italic("in *Spin* theory")),
            (Vec::<&str>::new(), vec!["*Spin*"]),
            "two titled footnotes on one line, then a real italic",
        )
        .expect("the star inside `[^*…]` is part of the marker, never emphasis");
    }
}

mod notes {
    use super::*;

    #[test]
    fn sources_number_by_first_citation_not_by_definition_order() {
        let first_b = compute("one[^b] two[^a]\n\n[^a]: A.\n[^b]: B.");
        let first_a = compute("one[^a] two[^b]\n\n[^a]: A.\n[^b]: B.");
        is(
            (replaced(&first_b, 0), replaced(&first_a, 0)),
            (vec!["[1]".to_string(), "[2]".to_string()], vec!["[1]".to_string(), "[2]".to_string()]),
            "the same two definitions cited in either order",
        )
        .expect("whichever is cited first is [1]");
        let entries = |m: &Markup| m.notes.iter().map(|e| e.marker.clone() + &e.paragraphs[0][0].text).collect::<Vec<_>>();
        is(
            (entries(&first_b), entries(&first_a)),
            (vec!["[1]B.".to_string(), "[2]A.".to_string()], vec!["[1]A.".to_string(), "[2]B.".to_string()]),
            "the reference list of each",
        )
        .expect("the list follows the numbers, not where the definitions sit");
    }

    #[test]
    fn a_marker_with_no_definition_stays_text() {
        is(
            (replaced(&compute("claim[^nowhere]"), 0), replaced(&compute("claim[^x]\n\n[^x]: X."), 0)),
            (Vec::<String>::new(), vec!["[1]".to_string()]),
            "an undefined label beside a defined one",
        )
        .expect("only a defined label becomes a number");
    }

    #[test]
    fn a_marker_inside_a_definition_is_numbered_where_the_definition_is_written() {
        let below = compute("a[^a]\nc[^c]\n\n[^a]: cites[^b]\n[^b]: B\n[^c]: C");
        let above = compute("a[^a]\n[^a]: cites[^b]\n\nc[^c]\n\n[^b]: B\n[^c]: C");
        let numbers = |m: &Markup, line: usize| replaced(m, line);
        is(
            (numbers(&below, 1), numbers(&above, 3)),
            (vec!["[2]".to_string()], vec!["[3]".to_string()]),
            "c cited after a definition that cites b, with the definition below c and above it",
        )
        .expect("a definition's own markers count at the definition's place in the text");
    }

    #[test]
    fn notes_are_lettered_terms_show_their_words_and_the_lists_go_notes_terms_sources() {
        let m = compute("x[^s] y[^#n] z[^*A Term] w[*inline aside]\n\n[^s]: S\n[^#n]: N\n[^*A Term]: T");
        is(
            replaced(&m, 0),
            vec!["[1]".to_string(), "[a]".to_string(), "A Term".to_string(), "[b]".to_string()],
            "one of each marker on a line",
        )
        .expect("a source numbers, a note letters, a term shows its words");
        is(
            m.notes.iter().map(|e| (e.kind, e.marker.clone())).collect::<Vec<_>>(),
            vec![
                (NoteKind::Note, "[a]".to_string()),
                (NoteKind::Note, "[b]".to_string()),
                (NoteKind::Term, "A Term".to_string()),
                (NoteKind::Source, "[1]".to_string()),
            ],
            "the generated lists",
        )
        .expect("Notes, then Terms, then References");
    }

    #[test]
    fn every_marker_opens_the_entry_whose_marker_it_draws() {
        let m = compute("x[^s] y[^#n] z[^*T]\n\n[^s]: S\n[^#n]: N\n[^*T]: T");
        let opened: Vec<(String, String)> = m.lines[0]
            .marks
            .iter()
            .filter_map(|mk| match mk {
                Mark::Replace { text, entry, .. } => Some((text.clone(), m.notes[*entry].marker.clone())),
                _ => None,
            })
            .collect();
        is(
            opened,
            vec![
                ("[1]".to_string(), "[1]".to_string()),
                ("[a]".to_string(), "[a]".to_string()),
                ("T".to_string(), "T".to_string()),
            ],
            "a source cited before the note and the term that list ahead of it",
        )
        .expect("each marker's entry is the one the lists draw for it, though the lists reorder them");
    }

    #[test]
    fn every_definition_line_collapses_and_its_indented_paragraph_belongs_to_it() {
        let m = compute("x[^a]\n\n[^a]: first\n\n    second\n\nafter");
        is(
            m.lines.iter().map(|l| l.collapse).collect::<Vec<_>>(),
            vec![false, false, true, true, true, false, false],
            "a definition with an indented second paragraph, then prose",
        )
        .expect("the definition's lines collapse and the prose after it does not");
        is(
            m.notes[0].paragraphs.iter().map(|p| p[0].text.clone()).collect::<Vec<_>>(),
            vec!["first".to_string(), "second".to_string()],
            "the entry's paragraphs",
        )
        .expect("the indented paragraph is the definition's second");
    }
}

mod styles {
    use super::*;

    const STATUS: &str = "\\style {\n    style Good { background: #45e08b; }\n    style Bad { background: #ff7878; }\n    rule status {\n        \"[√]\" => Good,\n        \"[x]\" => Bad,\n    }\n    rule speed { ..1 GHz => Bad, 5 GHz.. => Good }\n    table T { body => status, }\n}\\\n";

    fn table_of(body: &str) -> Vec<Vec<Cell>> {
        let text = format!("{STATUS}\n{body}");
        let m = compute(&text);
        let start = text.split('\n').position(|l| l.starts_with('|')).expect("the body holds a table");
        m.tables[&start].clone()
    }

    #[test]
    fn a_token_at_the_edge_of_a_cell_styles_it_and_is_removed_and_one_in_the_middle_does_not() {
        let rows = table_of("\\T\\\n| a | b |\n|---|---|\n| [ √ ] works | it [√] works |");
        is(
            (rows[1][0].look.background, texts(&rows[1][0].pieces)),
            (Some(Rgba::opaque(0x45, 0xe0, 0x8b)), vec![("works".to_string(), Role::Text)]),
            "a padded tick leading a cell",
        )
        .expect("the tick is matched despite its padding, colours the cell and leaves the text");
        is(
            (rows[1][1].look.background, texts(&rows[1][1].pieces)),
            (None, vec![("it [√] works".to_string(), Role::Text)]),
            "the same tick in mid-sentence",
        )
        .expect("a token only matches at the start or the end");
    }

    #[test]
    fn a_range_converts_si_prefixes_and_a_unit_that_does_not_fit_never_matches() {
        let m = compute(&format!("{STATUS}\n\\speed{{800 MHz}}\\ and \\speed{{10 yr}}\\ and \\speed{{6 GHz}}\\"));
        let line = STATUS.split('\n').count();
        let paints: Vec<Option<Rgba>> = m.lines[line]
            .marks
            .iter()
            .filter_map(|mk| match mk {
                Mark::Paint { look, .. } => Some(look.background),
                _ => None,
            })
            .collect();
        is(
            paints,
            vec![Some(Rgba::opaque(0xff, 0x78, 0x78)), Some(Rgba::opaque(0x45, 0xe0, 0x8b))],
            "800 MHz, 10 yr and 6 GHz against `..1 GHz` and `5 GHz..`",
        )
        .expect("800 MHz is under 1 GHz, 6 GHz is over 5, and years never compare with hertz");
    }

    #[test]
    fn a_tag_in_a_cell_beats_the_binding_and_an_undefined_name_stays_text() {
        let rows = table_of("\\T\\\n| a | b |\n|---|---|\n| [√] \\Bad{tagged}\\ | \\Nope{kept}\\ |");
        is(
            (rows[1][0].look.background, texts(&rows[1][0].pieces)),
            (Some(Rgba::opaque(0xff, 0x78, 0x78)), vec![("[√] tagged".to_string(), Role::Text)]),
            "a cell the rule would make Good, tagged Bad",
        )
        .expect("the cell's own tag wins and the rule never runs");
        is(
            texts(&rows[1][1].pieces),
            vec![("\\Nope{kept}\\".to_string(), Role::Text)],
            "a tag naming no style",
        )
        .expect("an undefined name prints as written");
    }

    #[test]
    fn the_binding_reaches_only_the_table_right_after_it() {
        let rows = table_of("\\T\\\n\nprose\n| a |\n|---|\n| [√] x |");
        is(rows[1][0].look.background, None, "a binding with a paragraph between it and the table")
            .expect("prose between the tag and the table drops the binding");
    }

    #[test]
    fn a_background_with_no_color_gets_the_text_that_contrasts_more() {
        is(
            (contrast_text(Rgba::opaque(0x45, 0xe0, 0x8b)), contrast_text(Rgba::opaque(0x8b, 0x1e, 0x1e))),
            (DARK_TEXT, LIGHT_TEXT),
            "a light green and a dark red",
        )
        .expect("light backgrounds take dark text and dark ones light");
        is(
            Look::from_css("background: #45e08b; color: navy").with_contrast().color,
            Some(Ink::Css(Rgba::opaque(0, 0, 128))),
            "a background with its own colour",
        )
        .expect("a stated colour is kept");
    }

    #[test]
    fn the_style_block_and_its_tag_lines_collapse_and_never_read_as_cordial() {
        let text = format!("{STATUS}\\T\\\n| a |\n|---|\n| b |");
        let m = compute(&text);
        let block = STATUS.split('\n').count() - 1;
        is(
            m.lines.iter().take(block + 1).map(|l| l.collapse).collect::<Vec<_>>(),
            vec![true; block + 1],
            "every line of the block and the binding line",
        )
        .expect("the definition and the tag vanish from the page");
        let kinds: Vec<_> = crate::doc::classify_document(&text).into_iter().take(block).map(|c| c.kind).collect();
        is(kinds, vec![crate::doc::LineKind::Style; block], "the block's line kinds")
            .expect("`table T { body => status, }` is style, never an assignment");
    }
}

mod document {
    use super::*;

    #[test]
    fn a_list_group_paints_its_label_and_each_child_s_lead_term_by_position() {
        let m = compute("- Current *IN*\n    - Current *OUT*: shown.\n    - Voltage *OUT*: not yet.\n- Voltage *IN*\n    - Current *OUT*: strain.");
        let lead = |line: usize| {
            m.lines[line].marks.iter().find_map(|mk| match mk {
                Mark::Paint { look, .. } => look.color,
                _ => None,
            })
        };
        is(
            (lead(1), lead(2), lead(4)),
            (Some(Ink::Slot(0)), Some(Ink::Slot(1)), Some(Ink::Slot(0))),
            "the first and second child of one group and the first of the next",
        )
        .expect("the nth child of every group takes the nth colour");
        is((lead(0), lead(3)), (Some(Ink::Slot(0)), Some(Ink::Slot(1))), "the two group labels")
            .expect("each group label takes its group's colour");
    }

    #[test]
    fn a_group_s_band_runs_from_its_label_to_its_last_written_line_and_names_each_child() {
        let m = compute("- Flux *IN*\n    - Current *OUT*: shown.\n\n      ![a.svg]()\n\n    - Voltage *OUT*: yes.\n\n- Next\n    - Lead: text.");
        type Seen = (Option<u8>, bool, bool, bool);
        let bands: Vec<Option<Seen>> = m.lines.iter().map(|l| l.band.map(|b| (b.child, b.top, b.bottom, b.opens_child))).collect();
        is(
            bands,
            vec![
                Some((None, true, false, false)),
                Some((Some(0), false, false, true)),
                Some((Some(0), false, false, false)),
                Some((Some(0), false, false, false)),
                Some((Some(0), false, false, false)),
                Some((Some(1), false, true, true)),
                None,
                Some((None, true, false, false)),
                Some((Some(0), false, true, true)),
            ],
            "a group whose first child holds a picture, a blank line, then a second group",
        )
        .expect("each panel covers its label, children and pictures, and the blank line between them is neither's");
    }

    #[test]
    fn a_lead_term_lifts_onto_its_own_line_and_its_colon_hides_but_a_long_one_stays() {
        let short = compute("- G\n    - Current *OUT*: shown.");
        let long = compute(&format!("- G\n    - {}: shown.", "w".repeat(41)));
        let hides = |m: &Markup| m.lines[1].marks.iter().filter_map(|mk| match mk {
            Mark::Hide(r) => Some((r.start, r.end)),
            _ => None,
        }).collect::<Vec<_>>();
        is(
            ((short.lines[1].lead.clone(), hides(&short)), (long.lines[1].lead.clone(), hides(&long))),
            ((Some(6..19), vec![(19, 21)]), (None, Vec::new())),
            "a 13-character lead and a 41-character one",
        )
        .expect("a short lead lifts and its colon and the space after it hide; a long one is ordinary text");
    }

    #[test]
    fn a_keypoint_hides_its_marker_and_a_quote_does_not() {
        let hides = |text: &str| {
            compute(text).lines[0].marks.iter().filter_map(|m| match m {
                Mark::Hide(r) => Some((r.start, r.end)),
                _ => None,
            }).collect::<Vec<_>>()
        };
        is((hides("!> said louder"), hides("> quoted")), (vec![(0, 3)], Vec::new()), "a keypoint and a quote")
            .expect("`!> ` is concealed and `> ` is left to the quote's own drawing");
    }
}
