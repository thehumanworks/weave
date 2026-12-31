//! Exercise the same actions as a real editor. No provider, listener or run
//! is needed to inspect a draft or prove that its history is reversible.
use super::*;
use std::{collections::BTreeMap, fs};

#[test]
fn one_undoable_edit_keeps_the_open_document_and_conflict_base() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("blank.json");
    let original = br#"{"version":1, "$schema":"local.json", "nodes":[], "edges":[]}"#;
    for (shortcut, sample, effects) in [
        (
            "S11",
            &include_bytes!("../../../examples/triggers.json")[..],
            BTreeMap::new(),
        ),
        (
            "S22",
            &include_bytes!("../../../examples/review.json")[..],
            BTreeMap::from([("agent", 3), ("shell", 1)]),
        ),
    ] {
        fs::write(&path, original).unwrap();
        let mut e = Editor::open(&path, 2).unwrap();
        let blank = e.graph().clone();
        let mut expected = parse(sample).unwrap();
        expected.schema.clone_from(&blank.schema);
        layout::place_missing(&mut expected);
        assert_eq!(expected.validate().unwrap().effects(), effects);
        // Repeating the numeric shortcut on the canvas has no side effects.
        keys(&mut e, shortcut);
        assert_eq!(e.graph(), &expected);
        assert_eq!(e.draft.outputs, expected.draft().unwrap().outputs);
        assert_eq!(e.undo.len(), 1);
        assert!(e.dirty() && !e.live.running() && e.live.run_id.is_empty());
        assert_eq!(e.doc.path(), path);
        assert_eq!(e.doc.original_bytes(), Some(original.as_slice()));
        assert_eq!(fs::read(&path).unwrap(), original.as_slice());
        e.pick(1, screen());
        keys(&mut e, "zS");
        e.event(Event::Paste("2r".into()), screen()).unwrap();
        e.event(Event::Key(Key::Esc), screen()).unwrap();
        assert_eq!(e.graph(), &blank);
        assert!(!e.dirty() && e.undo.is_empty());
        keys(&mut e, "y");
        assert_eq!(e.graph(), &expected);
        assert_eq!(e.selected, 1);
        // A person saved the original draft with one whitespace change.
        let changed = [original.as_slice(), b"\n"].concat();
        fs::write(&path, &changed).unwrap();
        assert!(e.doc.save().is_err());
        assert_eq!(fs::read(&path).unwrap(), changed);
        assert!(e.dirty());
    }
}

#[test]
fn a_dirty_blank_keeps_the_edit_that_removed_the_final_card() {
    let mut e = editor(json!({"version":1,"edges":[],"nodes":[
        {"id":"memo","task":{"kind":"text_input","value":"draft 1"}}
    ]}));
    let original = e.graph().clone();
    for choice in ["S1", "S2"] {
        keys(&mut e, "d");
        assert!(e.dirty() && e.graph().nodes.is_empty());
        keys(&mut e, choice);
        assert!(e.redo.is_empty() && !e.graph().nodes.is_empty());
        keys(&mut e, "z");
        assert!(e.dirty() && e.graph().nodes.is_empty());
        keys(&mut e, "z");
        assert_eq!(e.graph(), &original);
        assert!(!e.dirty());
    }
}

#[test]
fn neither_open_nor_a_stale_choice_can_replace_existing_work() {
    let mut blank = editor(json!({"version":1,"nodes":[],"edges":[]}));
    keys(&mut blank, "S");
    let Mode::Menu(menu) = &blank.mode else {
        panic!()
    };
    let choices: Vec<_> = menu.items.iter().map(|item| &item.2).collect();
    assert_eq!(choices.len(), 2);
    // Zero cards can still mean real work. Enumerate every nonempty subset
    // of a card, a saved preset, a trigger and a nondefault failure policy.
    for bits in 1..16 {
        let mut draft = json!({"version":1,"nodes":[],"edges":[]});
        if bits & 1 != 0 {
            draft["nodes"] = json!([{"id":"draft","task":{"kind":"text_output"}}]);
        }
        if bits & 2 != 0 {
            draft["definitions"] = json!({"custom":{"kind":"shell","command":"cat"}});
        }
        if bits & 4 != 0 {
            draft["triggers"] = json!([{"kind":"webhook","id":"inbox"}]);
        }
        if bits & 8 != 0 {
            draft["on_failure"] = json!("rollback");
        }
        let mut e = editor(draft);
        let original = e.graph().clone();
        assert!(e.event(Event::Key(Key::Char('S')), screen()).is_err());
        for &choice in &choices {
            assert!(e.action(choice.clone(), screen()).is_err());
        }
        assert_eq!(e.graph(), &original, "mask {bits}");
        assert!(!e.dirty() && e.undo.is_empty() && e.redo.is_empty());
    }
}

#[test]
fn repeated_taps_do_not_choose_a_starter_save_or_run() {
    let tap = |e: &mut Editor, view: View, at| {
        for button in [Mouse::Down, Mouse::Up] {
            e.mouse(button, at, view).unwrap();
        }
    };
    // Cover every cell at the minimum size and around layout breakpoints.
    for cols in [22, 29, 30, 38, 55, 56, 67, 68, 111, 112, 124] {
        for rows in [9, 10, 11, 12, 13, 14, 15, 16, 20, 21, 22, 35] {
            let v = View::new(Size {
                cols,
                rows,
                pixel_width: 0,
                pixel_height: 0,
            });
            let cells =
                || (0..i32::from(rows)).flat_map(|y| (0..i32::from(cols)).map(move |x| (x, y)));
            for phone in [true, false] {
                let mut e = editor(json!({"version":1,"nodes":[],"edges":[]}));
                e.phone = phone;
                let entry: Vec<_> = cells()
                    .filter(|&p| matches!(v.button_at(&e, p), Some(Action::Starters)))
                    .collect();
                assert!(!entry.is_empty(), "{cols}×{rows} phone={phone}");
                let open = entry[entry.len() / 2];
                tap(&mut e, v, open);
                let choices: Vec<_> = cells()
                    .filter(|&p| matches!(v.button_at(&e, p), Some(Action::StartWith(_))))
                    .collect();
                assert!(!choices.is_empty());
                for p in entry {
                    assert!(
                        !matches!(v.button_at(&e, p), Some(Action::StartWith(_))),
                        "double tap at {p:?} on {cols}×{rows} inserts a draft"
                    );
                }
                tap(&mut e, v, open);
                assert!(!e.dirty() && matches!(e.mode, Mode::Menu(_)));
                tap(&mut e, v, choices[0]);
                assert!(e.dirty() && matches!(e.mode, Mode::Canvas));
                assert_eq!(e.phone, phone);
                for p in choices {
                    assert!(
                        !matches!(
                            v.button_at(&e, p),
                            Some(Action::Run | Action::Save | Action::SaveQuit | Action::Stop)
                        ),
                        "double tap at {p:?} on {cols}×{rows} could save or run"
                    );
                }
            }
        }
    }
}
