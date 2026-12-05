use handshake_text_mechanics::buffer::TextBuffer;
use handshake_text_mechanics::render_decorations::{
    bracket_pair_color_indices, bracket_pair_color_indices_in_segments, find_matching_bracket,
    indent_guide_x, indent_level_of,
};

#[test]
fn indices_preserve_original_utf8_ranges_and_depth_wrap() {
    let buffer = TextBuffer::new("中([{x}])");
    assert_eq!(
        bracket_pair_color_indices(&buffer, 0..buffer.len_bytes(), 2),
        vec![
            (3..4, 0),
            (4..5, 1),
            (5..6, 0),
            (7..8, 0),
            (8..9, 1),
            (9..10, 0)
        ]
    );
}

#[test]
fn segments_skip_hidden_brackets_and_continue_depth() {
    let buffer = TextBuffer::new("([{hidden}])");
    assert_eq!(
        bracket_pair_color_indices_in_segments(&buffer, &[0..2, 10..12], 3),
        vec![(0..1, 0), (1..2, 1), (10..11, 1), (11..12, 0)]
    );
    let full = 0..buffer.len_bytes();
    assert_eq!(
        bracket_pair_color_indices(&buffer, full.clone(), 3),
        bracket_pair_color_indices_in_segments(&buffer, &[full], 3)
    );
}

#[test]
fn empty_palette_and_clamped_windows_return_no_entries() {
    let buffer = TextBuffer::new("()");
    assert!(bracket_pair_color_indices(&buffer, 0..2, 0).is_empty());
    assert!(bracket_pair_color_indices(&buffer, 8..10, 2).is_empty());
    assert!(bracket_pair_color_indices_in_segments(&buffer, &[8..10], 2).is_empty());
    assert!(bracket_pair_color_indices_in_segments(&buffer, &[], 2).is_empty());
}

#[test]
fn bracket_matching_and_indent_geometry_remain_available() {
    let buffer = TextBuffer::new("    (x)");
    let pair = find_matching_bracket(&buffer, 4).unwrap();
    assert_eq!((pair.open_byte, pair.close_byte), (4, 6));
    assert_eq!(indent_level_of(&buffer, 0, 4), 1);
    assert_eq!(indent_guide_x(20.0, 2, 4, 8.0), 52.0);
}

#[cfg(feature = "ecolor")]
#[test]
fn legacy_color_signatures_and_outputs_remain_compatible() {
    use handshake_text_mechanics::render_decorations::{
        bracket_pair_colors, bracket_pair_colors_in_segments,
    };
    use std::ops::Range;

    let whole: fn(
        &TextBuffer,
        Range<usize>,
        &[ecolor::Color32],
    ) -> Vec<(Range<usize>, ecolor::Color32)> = bracket_pair_colors;
    let segments: fn(
        &TextBuffer,
        &[Range<usize>],
        &[ecolor::Color32],
    ) -> Vec<(Range<usize>, ecolor::Color32)> = bracket_pair_colors_in_segments;
    let buffer = TextBuffer::new("([{hidden}])");
    let palette = [ecolor::Color32::RED, ecolor::Color32::GREEN];
    assert_eq!(
        whole(&buffer, 0..buffer.len_bytes(), &palette),
        vec![
            (0..1, palette[0]),
            (1..2, palette[1]),
            (2..3, palette[0]),
            (9..10, palette[0]),
            (10..11, palette[1]),
            (11..12, palette[0])
        ]
    );
    assert_eq!(
        segments(&buffer, &[0..2, 10..12], &palette),
        vec![
            (0..1, palette[0]),
            (1..2, palette[1]),
            (10..11, palette[1]),
            (11..12, palette[0])
        ]
    );
    assert!(whole(&buffer, 0..buffer.len_bytes(), &[]).is_empty());
    assert!(segments(&buffer, &[0..2], &[]).is_empty());
}
