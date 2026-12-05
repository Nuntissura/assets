use handshake_text_mechanics::text_intl::{
    reorder_line, reorder_paragraphs, Direction, ReorderedParagraph,
};

fn visual_text(input: &str, paragraphs: &[ReorderedParagraph]) -> String {
    let mut visual = String::new();
    for paragraph in paragraphs {
        visual.push_str(&paragraph.line.visual_text);
        visual.push_str(&input[paragraph.separator_range.clone()]);
    }
    visual
}

#[test]
fn all_paragraphs_keep_independent_direction_and_global_ranges() {
    let text = "אב\nabc\nגד";
    let paragraphs = reorder_paragraphs(text);
    assert_eq!(paragraphs.len(), 3);
    assert_eq!(visual_text(text, &paragraphs), "בא\nabc\nדג");
    assert_eq!(paragraphs[0].logical_range, 0..4);
    assert_eq!(paragraphs[0].separator_range, 4..5);
    assert_eq!(paragraphs[0].line.base, Direction::Rtl);
    assert_eq!(paragraphs[1].logical_range, 5..8);
    assert_eq!(paragraphs[1].separator_range, 8..9);
    assert_eq!(paragraphs[1].line.base, Direction::Ltr);
    assert_eq!(paragraphs[2].logical_range, 9..13);
    assert_eq!(paragraphs[2].separator_range, 13..13);
    assert_eq!(paragraphs[2].line.base, Direction::Rtl);
    assert_eq!(paragraphs[2].line.runs[0].logical_range, 9..13);
}

#[test]
fn later_paragraph_find_and_caret_use_original_byte_offsets() {
    let text = "אב x\nC גד";
    let paragraphs = reorder_paragraphs(text);
    assert_eq!(paragraphs.len(), 2);
    assert_eq!(paragraphs[0].line.base, Direction::Rtl);
    assert_eq!(paragraphs[0].line.visual_text, "x בא");
    assert_eq!(paragraphs[1].line.base, Direction::Ltr);
    assert_eq!(paragraphs[1].line.visual_text, "C דג");

    let find_start = text.find("גד").unwrap();
    let find_end = find_start + "גד".len();
    let run = paragraphs[1]
        .line
        .runs
        .iter()
        .find(|run| run.logical_range == (find_start..find_end))
        .unwrap();
    assert!(run.rtl);
    assert_eq!(&text[run.logical_range.clone()], "גד");
    assert_eq!(find_start, 9);
    assert_eq!(find_end, 13);
    assert!(find_start > text[..find_start].chars().count());
    assert_eq!(&text[find_start..find_start + 'ג'.len_utf8()], "ג");
    assert_eq!(paragraphs[1].logical_range.start, 7);
}

#[test]
fn separators_blank_and_trailing_paragraphs_are_preserved() {
    for separator in [
        "\n", "\r", "\r\n", "\u{85}", "\u{2029}", "\u{1c}", "\u{1d}", "\u{1e}",
    ] {
        let text = format!("אב{separator}{separator}גד{separator}");
        let paragraphs = reorder_paragraphs(&text);
        assert_eq!(paragraphs.len(), 4, "{separator:?}");
        assert_eq!(
            visual_text(&text, &paragraphs),
            format!("בא{separator}{separator}דג{separator}"),
            "{separator:?}"
        );
        assert!(paragraphs[1].logical_range.is_empty());
        assert!(paragraphs[1].line.runs.is_empty());
        assert_eq!(paragraphs[3].logical_range, text.len()..text.len());
        assert_eq!(paragraphs[3].separator_range, text.len()..text.len());
        let mut cursor = 0;
        for paragraph in &paragraphs {
            assert_eq!(paragraph.logical_range.start, cursor);
            assert_eq!(paragraph.logical_range.end, paragraph.separator_range.start);
            cursor = paragraph.separator_range.end;
        }
        assert_eq!(cursor, text.len());
        for paragraph in &paragraphs[..3] {
            assert_eq!(&text[paragraph.separator_range.clone()], separator);
        }
    }
}

#[test]
fn line_separator_follows_unicode_bidi_paragraph_classification() {
    let text = "abc\u{2028}def";
    let paragraphs = reorder_paragraphs(text);
    assert_eq!(paragraphs.len(), 1);
    assert_eq!(paragraphs[0].logical_range, 0..text.len());
    assert!(paragraphs[0].separator_range.is_empty());
    assert_eq!(paragraphs[0].line.visual_text, text);
    assert_eq!(paragraphs[0].line.runs[0].logical_range, 0..text.len());
}

#[test]
fn runs_and_separators_cover_every_original_byte_once() {
    let text = "אב\u{5b0} 😀\r\n中文\u{85}גד e\u{301}\u{2029}";
    let paragraphs = reorder_paragraphs(text);
    let mut coverage = vec![0; text.len()];
    for paragraph in &paragraphs {
        let mut content_bytes = 0;
        for run in &paragraph.line.runs {
            assert!(run.logical_range.start >= paragraph.logical_range.start);
            assert!(run.logical_range.end <= paragraph.logical_range.end);
            assert!(text.is_char_boundary(run.logical_range.start));
            assert!(text.is_char_boundary(run.logical_range.end));
            content_bytes += run.logical_range.len();
            for count in &mut coverage[run.logical_range.clone()] {
                *count += 1;
            }
        }
        assert_eq!(content_bytes, paragraph.logical_range.len());
        assert_eq!(paragraph.line.visual_text.len(), content_bytes);
        for count in &mut coverage[paragraph.separator_range.clone()] {
            *count += 1;
        }
    }
    assert!(coverage.iter().all(|count| *count == 1));
    assert!(visual_text(text, &paragraphs).contains("ב\u{5b0}א"));
    assert!(visual_text(text, &paragraphs).contains("e\u{301}"));
}

#[test]
fn single_line_behavior_and_empty_input_remain_compatible() {
    for text in ["", "abc 123", "中文", "אב", "אב x", "e\u{301} אב", "😀 אב"] {
        let paragraphs = reorder_paragraphs(text);
        assert_eq!(paragraphs.len(), 1);
        assert_eq!(paragraphs[0].line, reorder_line(text));
        assert_eq!(paragraphs[0].logical_range, 0..text.len());
        assert_eq!(paragraphs[0].separator_range, text.len()..text.len());
    }
}
