//! Lane SMB-PALETTE-MODEL-1 (feature `viewer`; [STU-SHL-041], MENU-INV-6, MENU-INV-4, [STU-SHL-013]): the command
//! palette's model, `view::palette`. Every menu leaf and every `palette_only` catalog command is one row; a leaf row
//! carries its menu path as a breadcrumb and the menu node's own availability record; one matcher (subsequence,
//! contiguity and word-start bonuses) with a once-built index that answers what the plain predicate answers.
//!
//! Limits of this slice, pinned here: a `palette_only` row has no availability (`None`) and is refused
//! `palette_only_not_runnable`; the matcher reads the label only.
//! NOT_PROVEN here: a palette surface (no host draws these rows yet), [STU-SHL-109] test 7b.
#![cfg(feature = "viewer")]

mod support_context;

use hsk_studio_harness_core::document_new::{DocumentProfile, NewDocument};
use hsk_studio_harness_view::view::Viewer;
use hsk_studio_harness_view::view::menu_tree::descriptors::{MenuBar, MenuNode, MenuNodeKind};
use hsk_studio_harness_view::view::menu_tree::{self, MenuContext};
use hsk_studio_harness_view::view::palette::{self, Home, Palette};
use hsk_studio_harness_view::view::render::Prefer;
use hsk_studio_harness_view::view::shell::encode_recent;
use std::collections::{BTreeMap, BTreeSet};

/// No document.
fn empty() -> Viewer {
    support_context::viewer(Prefer::Cpu)
}

/// A raster document with its background layer selected.
fn selected() -> Viewer {
    let mut v = empty();
    v.new_document(&NewDocument::new(DocumentProfile::Raster, Some((64.0, 64.0))), None).expect("a new raster document");
    let top = v.layers().first().expect("the background layer").layer_id.clone();
    v.select(Some(top));
    v
}

/// The two states every row test runs in.
fn states() -> Vec<(&'static str, Viewer)> {
    vec![("no document", empty()), ("a document with a selection", selected())]
}

/// Every leaf of `bar` that is a command (an item that is not a data label), in tree order: its node and its label
/// path joined with the breadcrumb separator.
fn leaves(bar: &MenuBar) -> Vec<(&MenuNode, String)> {
    bar.walk().into_iter().filter(|w| w.node.kind == MenuNodeKind::Item && !w.node.data_label).map(|w| (w.node, w.path.join(palette::BREADCRUMB_SEPARATOR))).collect()
}

fn ids_and_scores(hits: &[palette::Hit<'_>]) -> Vec<(String, i64)> {
    hits.iter().map(|h| (h.entry.row.id.clone(), h.score)).collect()
}

/// What a search must answer, from the definition alone: every row `palette::score` matches, best score first, equal
/// scores in tree order.
fn expected(p: &Palette<'_>, query: &str) -> Vec<(String, i64)> {
    let mut out: Vec<(String, i64)> = p.entries().iter().filter_map(|e| palette::score(query, &e.row.label).expect("a valid query").map(|s| (e.row.id.clone(), s))).collect();
    out.sort_by(|a, b| b.1.cmp(&a.1));
    out
}

/// MENU-INV-6, both ways: every menu leaf has exactly one row, and every row is a menu leaf or a `PALETTE_ONLY`
/// command with its typed reason. No row for anything else; a recent-file entry (a data label) has none.
#[test]
fn every_menu_leaf_has_one_row_and_every_row_is_a_leaf_or_a_palette_only_command() {
    for (state, mut v) in states() {
        // One recent file, so FILE > Open Recent holds a data label beside Clear Recent.
        let loaded = v.load_recent(&encode_recent(&[std::env::temp_dir().join("hsk-palette-recent.handshake")]));
        let (bar, _) = v.studio_menu(&MenuContext::everything());
        let p = palette::view(&bar);
        let entries = p.entries();
        assert_eq!(p.len(), entries.len(), "{state}");
        assert!(!p.is_empty(), "{state}: the palette lists rows");
        let mut count: BTreeMap<&str, usize> = BTreeMap::new();
        for e in &entries {
            *count.entry(e.row.id.as_str()).or_default() += 1;
        }
        assert!(count.values().all(|n| *n == 1), "{state}: a row id is listed once: {:?}", count.iter().filter(|(_, n)| **n != 1).collect::<Vec<_>>());

        // The menu never contains a leaf the palette cannot find.
        let leaves = leaves(&bar);
        assert!(leaves.len() > 100, "{state}: the designed tree's leaves: {}", leaves.len());
        for (node, _) in &leaves {
            let e = p.entry(&node.id).unwrap_or_else(|| panic!("{state}: leaf {} has no palette row", node.id));
            assert!(matches!(e.row.home, Home::Menu { .. }), "{state}: {} is a menu row", node.id);
        }
        // The shell's grafted leaves are leaves like any other.
        assert!(p.entry("studio.document.open_recent.clear").is_some(), "{state}: FILE > Open Recent > Clear Recent");

        // The palette never invents a command the menu lacks.
        let catalog = v.ui_catalog().expect("ui catalog");
        let commands: BTreeSet<&str> = catalog.rows().iter().filter(|d| d.author_id.starts_with("studio.command.")).filter_map(|d| d.command_id.as_deref()).collect();
        let declared: BTreeMap<&str, menu_tree::Unreached> = menu_tree::PALETTE_ONLY.iter().copied().collect();
        let leaf_ids: BTreeSet<&str> = leaves.iter().map(|(n, _)| n.id.as_str()).collect();
        for e in &entries {
            match &e.row.home {
                Home::Menu { .. } => assert!(leaf_ids.contains(e.row.id.as_str()), "{state}: row {} is not a menu leaf", e.row.id),
                Home::PaletteOnly(reason) => {
                    assert_eq!(declared.get(e.row.id.as_str()), Some(reason), "{state}: row {} is not a PALETTE_ONLY command with this reason", e.row.id);
                    assert!(commands.contains(e.row.id.as_str()), "{state}: row {} is not a catalog command", e.row.id);
                    assert!(!leaf_ids.contains(e.row.id.as_str()), "{state}: {} is a leaf and palette_only", e.row.id);
                }
            }
        }
        for (command, _) in menu_tree::PALETTE_ONLY {
            assert_eq!(count.get(command), Some(&1), "{state}: palette_only command {command} has one row");
        }
        assert_eq!(entries.len(), leaves.len() + menu_tree::PALETTE_ONLY.len(), "{state}: leaves plus palette_only, nothing else");

        // A data label is a document, not a command: no row.
        let data: Vec<&str> = bar.walk().into_iter().filter(|w| w.node.data_label).map(|w| w.node.id.as_str()).collect::<Vec<_>>();
        for id in &data {
            assert!(p.entry(id).is_none(), "{state}: data label {id} has a row");
        }
        if data.is_empty() {
            println!("NOT_PROVEN: {state}: no recent-file data label in the bar (load_recent answered {loaded:?})");
        }
    }
}

/// Lead ruling 3: the palette's own static row set is the designed tree's leaves, then `PALETTE_ONLY`, in order, so
/// the two statics cannot drift; and it is built once (the same allocation on every call and after searches).
#[test]
fn the_static_row_set_is_the_designed_tree_plus_palette_only_and_is_built_once() {
    let index = palette::index();
    let designed = &menu_tree::template().bar;
    let mut want: Vec<(String, Option<String>)> = leaves(designed).into_iter().map(|(n, path)| (n.id.clone(), Some(path))).collect();
    want.extend(menu_tree::PALETTE_ONLY.iter().map(|(c, _)| ((*c).to_owned(), None)));
    assert!(want.len() > menu_tree::PALETTE_ONLY.len(), "the designed tree has leaves");
    let got: Vec<(String, Option<String>)> = index.rows().iter().map(|r| (r.id.clone(), r.breadcrumb().map(str::to_owned))).collect();
    assert_eq!(got, want);

    let rows = index.rows().as_ptr();
    let v = selected();
    let (bar, _) = v.studio_menu(&MenuContext::everything());
    for query in ["", "dup", "layer"] {
        let p = palette::view(&bar);
        assert!(!p.search(query).expect("a valid query").is_empty(), "{query:?} matches rows");
        assert!(std::ptr::eq(index, palette::index()), "the index is the same static after a search");
        assert_eq!(rows, palette::index().rows().as_ptr(), "the row set was not rebuilt");
    }
}

/// [STU-SHL-041]: a leaf's row carries its `menu_path` joined as a breadcrumb, equal to the tree's path of that node;
/// a `palette_only` row carries its reason code instead of a path. An alias leaf is a row of its own (lead ruling 5).
#[test]
fn a_leaf_row_carries_its_menu_path_as_a_breadcrumb_and_a_palette_only_row_its_reason() {
    for (state, v) in states() {
        let (bar, _) = v.studio_menu(&MenuContext::everything());
        let p = palette::view(&bar);
        let leaves = leaves(&bar);
        for (node, path) in &leaves {
            let e = p.entry(&node.id).unwrap_or_else(|| panic!("{state}: leaf {} has no palette row", node.id));
            assert_eq!(e.row.breadcrumb(), Some(path.as_str()), "{state}: {}", node.id);
            assert_eq!(e.row.label, node.label, "{state}: {}", node.id);
            assert_eq!(e.row.reason_code(), None, "{state}: {}", node.id);
            assert_eq!(e.row.alias_of, node.alias_of, "{state}: {}", node.id);
        }
        // Tree order: the leaf rows come in the bar's depth-first order, then the palette_only rows in table order.
        let order: Vec<String> = p.entries().iter().map(|e| e.row.id.clone()).collect();
        let want: Vec<String> = leaves.iter().map(|(n, _)| n.id.clone()).chain(menu_tree::PALETTE_ONLY.iter().map(|(c, _)| (*c).to_owned())).collect();
        assert_eq!(order, want, "{state}");

        let dup = p.entry("studio.object.layer.duplicate_layer").expect("OBJECT > Layer > Duplicate Layer");
        assert_eq!(dup.row.breadcrumb(), Some("OBJECT > Layer > Duplicate Layer\u{2026}"), "{state}");

        let catalog = v.ui_catalog().expect("ui catalog");
        for (command, reason) in menu_tree::PALETTE_ONLY {
            let e = p.entry(command).unwrap_or_else(|| panic!("{state}: palette_only command {command} has no row"));
            assert_eq!(e.row.home, Home::PaletteOnly(*reason), "{state}: {command}");
            assert_eq!(e.row.breadcrumb(), None, "{state}: {command}");
            assert_eq!(e.row.reason_code(), Some(reason.code()), "{state}: {command}");
            assert_eq!(e.row.alias_of, None, "{state}: {command}");
            let name = catalog.rows().iter().find(|d| d.command_id.as_deref() == Some(*command)).map(|d| d.display_name.clone());
            assert_eq!(Some(e.row.label.clone()), name, "{state}: {command} is labelled by its catalog display name");
        }

        for (alias, primary) in menu_tree::ALIASES {
            let a = p.entry(alias).unwrap_or_else(|| panic!("{state}: alias {alias} has no row"));
            let of = p.entry(primary).unwrap_or_else(|| panic!("{state}: primary {primary} has no row"));
            assert_eq!(a.row.alias_of.as_deref(), Some(*primary), "{state}: {alias}");
            assert_eq!(of.row.alias_of, None, "{state}: {primary}");
            assert_ne!(a.row.breadcrumb(), of.row.breadcrumb(), "{state}: {alias} keeps its own breadcrumb");
            assert_eq!(a.availability, of.availability, "{state}: {alias} shows its primary's record (MENU-INV-2)");
        }
    }
}

/// MENU-INV-4 and [STU-SHL-041] (ONE availability evaluation, the same reason code): a row's record is the menu
/// node's for the same Viewer state, byte for byte. A `palette_only` row has none in this slice (lead ruling 8).
#[test]
fn a_row_shows_the_menu_nodes_own_record_in_every_state() {
    let mut duplicate = Vec::new();
    for (state, v) in states() {
        let (bar, _) = v.studio_menu(&MenuContext::everything());
        let p = palette::view(&bar);
        for (node, _) in leaves(&bar) {
            let e = p.entry(&node.id).unwrap_or_else(|| panic!("{state}: leaf {} has no palette row", node.id));
            let a = e.availability.unwrap_or_else(|| panic!("{state}: leaf row {} has no record", node.id));
            assert_eq!(a, &node.availability, "{state}: {}", node.id);
            assert_eq!(a.json().to_string(), node.availability.json().to_string(), "{state}: {}", node.id);
            assert_eq!(a.reason_code, node.availability.reason_code, "{state}: {}", node.id);
            assert_eq!(a.reason_line(), node.availability.reason_line(), "{state}: {}", node.id);
        }
        for (command, _) in menu_tree::PALETTE_ONLY {
            let e = p.entry(command).unwrap_or_else(|| panic!("{state}: palette_only command {command} has no row"));
            assert_eq!(e.availability, None, "{state}: {command} has no menu node, so no record in this slice");
        }
        duplicate.push(p.entry("studio.object.layer.duplicate_layer").expect("Duplicate Layer").availability.expect("its record").is_available());
    }
    assert_eq!(duplicate, [false, true], "Duplicate Layer is greyed without a selection and available with one");
}

/// The matcher's definition ([STU-SHL-041]: subsequence matching with contiguity and word-boundary bonuses).
#[test]
fn the_matcher_is_subsequence_matching_with_contiguity_and_word_start_bonuses() {
    use palette::{GAP_COST, SCORE_CONTIGUOUS, SCORE_MATCH, SCORE_WORD_START, score};
    let s = |q: &str, label: &str| score(q, label).expect("a valid query");
    // A subsequence matches; a non-subsequence does not; order counts.
    assert!(s("dly", "Duplicate Layer").is_some());
    assert_eq!(s("dlx", "Duplicate Layer"), None);
    assert_eq!(s("ld", "Duplicate Layer"), None, "l then d is not in the label in that order");
    assert_eq!(s("duplicate layers", "Duplicate Layer"), None, "longer than the label");
    // Case and white space in the query do not count.
    assert!(s("duplay", "Duplicate Layer").is_some());
    assert_eq!(s("DUP LAY", "Duplicate Layer"), s("duplay", "Duplicate Layer"));
    assert_eq!(s("dup", "DUPLICATE"), s("dup", "duplicate"));
    // The empty query matches everything with score 0.
    assert_eq!(s("", "Duplicate Layer"), Some(0));
    assert_eq!(s("   ", "x"), Some(0));
    assert_eq!(s("", ""), Some(0));
    assert_eq!(s("a", ""), None);
    // A contiguous hit outranks a scattered one.
    assert_eq!(s("abc", "xabcx"), Some(3 * SCORE_MATCH + 2 * SCORE_CONTIGUOUS));
    assert_eq!(s("abc", "xaxbxcx"), Some(3 * SCORE_MATCH - 2 * GAP_COST));
    assert!(s("abc", "xabcx") > s("abc", "xaxbxcx"));
    // A word-start hit outranks a mid-word one.
    assert_eq!(s("lay", "Duplicate Layer"), Some(3 * SCORE_MATCH + 2 * SCORE_CONTIGUOUS + SCORE_WORD_START));
    assert_eq!(s("lay", "Display"), Some(3 * SCORE_MATCH + 2 * SCORE_CONTIGUOUS));
    assert!(s("lay", "Duplicate Layer") > s("lay", "Display"));
    assert!(s("l", "new_raster_layer") > s("l", "all"), "a character after `_` starts a word");
    // A skipped label character between two matches costs GAP_COST; skipped characters before the first match cost none.
    assert_eq!(s("ac", "abc"), Some(2 * SCORE_MATCH + SCORE_WORD_START - GAP_COST));
    assert_eq!(s("c", "abc"), Some(SCORE_MATCH));
    // The score is the BEST alignment's, not the first one's: `ab` in `a_xab` is the contiguous pair at the end.
    assert_eq!(s("ab", "a_xab"), Some(2 * SCORE_MATCH + SCORE_CONTIGUOUS));
    // The same question has the same answer.
    assert_eq!(s("duplay", "Duplicate Layer"), s("duplay", "Duplicate Layer"));
}

/// A search is the definition over the row set: every row the predicate matches, best score first, equal scores in
/// tree order; the empty query lists everything in tree order; the same query twice gives the same order.
#[test]
fn a_search_ranks_by_score_and_keeps_tree_order_on_ties() {
    let v = selected();
    let (bar, _) = v.studio_menu(&MenuContext::everything());
    let p = palette::view(&bar);
    let position: BTreeMap<String, usize> = p.entries().iter().enumerate().map(|(i, e)| (e.row.id.clone(), i)).collect();
    assert!(!position.is_empty(), "the palette lists rows");

    // The empty query: everything, in tree order, score 0.
    let all = p.search("").expect("the empty query");
    assert_eq!(ids_and_scores(&all), p.entries().iter().map(|e| (e.row.id.clone(), 0)).collect::<Vec<_>>());

    for query in ["dup", "duplay", "new", "layer", "l", "undo", "group", "e", "zzzzqq"] {
        let hits = p.search(query).expect("a valid query");
        let got = ids_and_scores(&hits);
        assert_eq!(got, expected(&p, query), "{query:?}");
        assert_eq!(got, ids_and_scores(&p.search(query).expect("a valid query")), "{query:?}: the same order twice");
        for pair in got.windows(2) {
            assert!(pair[0].1 >= pair[1].1, "{query:?}: best score first: {pair:?}");
            if pair[0].1 == pair[1].1 {
                assert!(position[&pair[0].0] < position[&pair[1].0], "{query:?}: a tie keeps tree order: {pair:?}");
            }
        }
        // A hit carries the record its row carries.
        for h in &hits {
            assert_eq!(Some(h.entry), p.entry(&h.entry.row.id), "{query:?}");
        }
    }
    assert!(p.search("zzzzqq").expect("a valid query").is_empty(), "nothing is labelled that way");
    let dup = p.search("duplay").expect("a valid query");
    let row = dup.iter().find(|h| h.entry.row.id == "studio.object.layer.duplicate_layer").expect("`dup lay` finds Duplicate Layer");
    assert_eq!(Some(row.score), palette::score("duplay", "Duplicate Layer\u{2026}").expect("a valid query"));
    assert!(dup.len() < all.len(), "a query narrows the list");
    // Several rows share a score for a one-letter query, so the tie rule was exercised.
    let one = ids_and_scores(&p.search("l").expect("a valid query"));
    assert!(one.windows(2).any(|w| w[0].1 == w[1].1), "`l` has ties");
}

/// [STU-SHL-041]: the semantic match predicate stays the definition and the index is its accelerator. For a fixed
/// query list, non-ASCII included, the indexed search answers exactly what the plain predicate answers over the whole
/// row set.
#[test]
fn the_indexed_search_answers_exactly_what_the_plain_predicate_answers() {
    let queries = [
        "", "a", "e", "z", "q", "dup", "new layer", "layer\u{2026}", "\u{2026}", "0", "1", "x9", "_", ".", "-", "&", "(", "zzzz", "DUPLICATE", "grp", "undo", "redo", "snap to", "\u{e9}", "\u{fc}n\u{ef}c\u{f6}d\u{e9}",
        "\u{5b57}", "caf\u{e9}", "\u{130}", "\u{df}", "a\u{2026}", "raster_layer", "summary", "export png",
    ];
    for (state, v) in states() {
        let (bar, _) = v.studio_menu(&MenuContext::everything());
        let p = palette::view(&bar);
        let mut matched = 0usize;
        for query in queries {
            let indexed = ids_and_scores(&p.search(query).expect("a valid query"));
            let plain = ids_and_scores(&p.search_plain(query).expect("a valid query"));
            assert_eq!(indexed, plain, "{state}: {query:?}");
            assert_eq!(plain, expected(&p, query), "{state}: {query:?}: the plain search is the definition");
            matched += usize::from(!plain.is_empty());
        }
        assert!(matched >= 10, "{state}: the query list matches rows: {matched}");
        // A non-ASCII query has an exact, non-empty answer: the rows whose label holds an ellipsis.
        let ellipsis = p.search("\u{2026}").expect("a valid query");
        assert!(!ellipsis.is_empty(), "{state}: labels with an ellipsis");
        assert!(ellipsis.iter().all(|h| h.entry.row.label.contains('\u{2026}')), "{state}");
        let holding = p.entries().iter().filter(|e| e.row.label.contains('\u{2026}')).count();
        assert_eq!(ellipsis.len(), holding, "{state}: every such row, and no other");
    }
}

/// Hostile queries: the caps at their exact edges, control characters, non-ASCII. A typed refusal or no match, never a
/// panic; a refusal's detail never holds the query.
#[test]
fn hostile_queries_are_refused_typed_or_match_nothing() {
    let v = selected();
    let (bar, _) = v.studio_menu(&MenuContext::everything());
    let p = palette::view(&bar);
    let code = |q: &str| p.search(q).map(|h| h.len()).map_err(|e| (e.code, e.detail));
    let too_long = |limit: &str, max: usize| Err(("palette_query_too_long", serde_json::json!({"limit": limit, "max": max})));

    assert_eq!((palette::MAX_QUERY_BYTES, palette::MAX_QUERY_CHARS), (256, 64));
    // The character cap: 64 pass, 65 are refused; white space does not count.
    assert!(code(&"a".repeat(64)).is_ok());
    assert_eq!(code(&"a".repeat(65)), too_long("characters", 64));
    assert!(code(&"a ".repeat(64)).is_ok(), "64 characters and 64 spaces");
    assert_eq!(code(&"a ".repeat(65)), too_long("characters", 64));
    // The byte cap: 256 pass, 257 are refused, before anything else is read.
    let edge = format!("{}{}", "a".repeat(64), " ".repeat(192));
    assert_eq!(edge.len(), 256);
    assert!(code(&edge).is_ok());
    assert_eq!(code(&format!("{edge} ")), too_long("bytes", 256));
    assert_eq!(code(&" ".repeat(257)), too_long("bytes", 256));
    assert_eq!(code(&"a".repeat(100_000)), too_long("bytes", 256));
    assert_eq!(code(&format!("{}\u{0}", "a".repeat(256))), too_long("bytes", 256), "the byte cap is checked first");
    // Non-ASCII at the caps: 64 three-byte characters are 192 bytes and pass; 86 are 258 bytes.
    assert_eq!(code(&"\u{5b57}".repeat(64)), Ok(0));
    assert_eq!(code(&"\u{5b57}".repeat(65)), too_long("characters", 64));
    assert_eq!(code(&"\u{5b57}".repeat(86)), too_long("bytes", 256));
    // Control characters.
    let control = |at: usize| Err(("palette_query_control_character", serde_json::json!({"at": at})));
    assert_eq!(code("du\u{0}p"), control(2));
    assert_eq!(code("\tdup"), control(0));
    assert_eq!(code("dup\n"), control(3));
    assert_eq!(code("a\u{7f}"), control(1));
    assert_eq!(code("\u{9b}"), control(0));
    assert_eq!(code("\u{1b}[31m"), control(0));
    // Non-ASCII that no label holds matches nothing; none panics.
    for q in ["\u{5b57}", "\u{1f600}", "e\u{301}", "\u{5d0}\u{5d1}", "\u{202e}dup", "\u{130}\u{130}", "\u{df}\u{df}", "\u{1c5}", "\u{feff}", "\u{200d}"] {
        let indexed = p.search(q).unwrap_or_else(|e| panic!("{q:?} refused: {e:?}"));
        let plain = p.search_plain(q).unwrap_or_else(|e| panic!("{q:?} refused: {e:?}"));
        assert_eq!(ids_and_scores(&indexed), ids_and_scores(&plain), "{q:?}");
    }
    assert_eq!(code("\u{5b57}"), Ok(0));
    assert_eq!(code("\u{1f600}"), Ok(0));
    // The plain search and the definition refuse the same way.
    for q in ["a".repeat(65), " ".repeat(257), "du\u{0}p".to_owned()] {
        let want = p.search(&q).map(|h| h.len()).map_err(|e| e.code);
        assert!(want.is_err(), "{q:?}");
        assert_eq!(p.search_plain(&q).map(|h| h.len()).map_err(|e| e.code), want, "{q:?}");
        assert_eq!(palette::score(&q, "Duplicate Layer").map(|_| 0).map_err(|e| e.code), want, "{q:?}");
    }
    // A label is read up to the label cap of the menu descriptors (256 characters): bounded work on a hostile label.
    assert_eq!(palette::score("a", &format!("{}a", "b".repeat(255))).expect("a valid query"), Some(palette::SCORE_MATCH));
    assert_eq!(palette::score("a", &format!("{}a", "b".repeat(256))).expect("a valid query"), None);
    assert_eq!(palette::score("a", &format!("{}a", "b".repeat(1_000_000))).expect("a valid query"), None);
}

/// How a row is run: a leaf row runs as its menu leaf (the same command, the same refusal), an alias runs its
/// primary; a `palette_only` row is listed and refused `palette_only_not_runnable` in this slice (lead ruling 8); an
/// id that is no row is `palette_row_unknown`. A refusal runs nothing.
#[test]
fn a_leaf_row_runs_as_its_menu_leaf_and_a_palette_only_row_is_refused() {
    // Layer IDs include the document's time fields. Both viewers must start from the same package.
    let path = std::env::temp_dir().join(format!("viewer-palette-{}.handshake", std::process::id()));
    selected().save(&path, false).unwrap();
    let twin = || {
        let mut v = empty();
        v.open(&path).unwrap();
        v.select(Some(v.layers().first().unwrap().layer_id.clone()));
        v
    };
    for (leaf, command) in [
        ("studio.object.layer.new", "layer.new_raster_layer"),
        ("studio.insert.layer.pixel_layer", "layer.new_raster_layer"),
        ("studio.object.layer.duplicate_layer", "layer.duplicate_layer"),
        ("studio.edit.duplicate", "layer.duplicate_layer"),
        ("studio.select.deselect", "layer.select"),
    ] {
        let (mut by_palette, mut by_menu) = (twin(), twin());
        let (bar, state) = by_palette.studio_menu(&MenuContext::everything());
        assert!(palette::view(&bar).entry(leaf).is_some(), "{leaf} is a palette row");
        let got = by_palette.run_palette_row_in(&bar, &state, leaf).unwrap();
        let (bar, state) = by_menu.studio_menu(&MenuContext::everything());
        let want = by_menu.run_menu_leaf_in(&bar, &state, leaf).unwrap();
        assert_eq!(got, want, "{leaf}");
        assert_eq!((got.id.as_str(), got.command.as_str()), (leaf, command), "{leaf}");
        for (viewer, run) in [(&by_palette, &got), (&by_menu, &want)] {
            let history = viewer.run().history();
            if command == "layer.select" {
                assert!(run.undo_name.is_none());
                assert_eq!(history["undo"], serde_json::json!([]));
            } else {
                let id = run.result.as_str().unwrap();
                assert!(viewer.layers().iter().any(|layer| layer.layer_id == id), "{leaf}: created layer");
                let label = run.undo_name.as_ref().unwrap();
                assert!(label.as_str().unwrap().ends_with(id), "{leaf}: {label}");
                assert_eq!(history["undo"], serde_json::json!([label]));
            }
        }
        assert_eq!(by_palette.layers().len(), by_menu.layers().len(), "{leaf}: the same document");
        assert_eq!(by_palette.run().history()["undo"], by_menu.run().history()["undo"], "{leaf}: the same undo names");
    }
    std::fs::remove_file(path).unwrap();

    // A greyed leaf: the menu's own refusal, with the node's record; nothing ran.
    let mut v = empty();
    let (bar, state) = v.studio_menu(&MenuContext::everything());
    let node = bar.find("studio.object.layer.duplicate_layer").expect("Duplicate Layer");
    assert!(!node.availability.is_available());
    let refused = v.run_palette_row_in(&bar, &state, "studio.object.layer.duplicate_layer").unwrap_err();
    assert_eq!(refused.code, menu_tree::reason_code_lower(&node.availability));
    assert_eq!(refused.availability.as_ref(), Some(&node.availability));
    assert_eq!(*refused, *v.run_menu_leaf_in(&bar, &state, "studio.object.layer.duplicate_layer").unwrap_err());

    // palette_only: listed, not run.
    let mut v = selected();
    let (bar, state) = v.studio_menu(&MenuContext::everything());
    let history = v.run().history();
    let (ops, layers) = (v.run().ops().len(), v.layers().len());
    for (command, reason) in menu_tree::PALETTE_ONLY {
        let refused = v.run_palette_row_in(&bar, &state, command).unwrap_err();
        assert_eq!(refused.code, "palette_only_not_runnable", "{command}");
        assert_eq!(refused.command.as_deref(), Some(*command), "{command}");
        assert_eq!(refused.availability, None, "{command}");
        assert_eq!(refused.detail, serde_json::json!({"reason": reason.code()}), "{command}");
    }
    // No row: an unknown id, a submenu, a title, the empty id.
    for id in ["no.such.row", "studio.object.layer", "object", "", "layer.duplicate_layer"] {
        let refused = v.run_palette_row_in(&bar, &state, id).unwrap_err();
        assert_eq!(refused.code, "palette_row_unknown", "{id:?}");
        assert_eq!((refused.command.clone(), refused.availability.clone()), (None, None), "{id:?}");
    }
    assert_eq!(v.run().history(), history, "a refusal leaves the history alone");
    assert_eq!((v.run().ops().len(), v.layers().len()), (ops, layers), "a refusal runs nothing");
}
