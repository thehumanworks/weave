//! Check the actual hit targets, including padding and the second row.
use super::*;

fn view(cols: u16) -> View {
    View::new(Size {
        cols,
        rows: 20,
        pixel_width: 0,
        pixel_height: 0,
    })
}

fn footer(view: View) -> impl Iterator<Item = Point> {
    (view.bar()..view.bar() + 2).flat_map(move |y| (0..i32::from(view.cols)).map(move |x| (x, y)))
}

#[test]
fn a_late_interrupt_or_hidden_quit_cannot_drop_an_unapplied_field() {
    let mut e =
        editor(serde_json::from_slice(include_bytes!("../../../examples/triggers.json")).unwrap());
    let phone = view(22);
    let small = view(19);
    e.mode = Mode::Edit(Field::Text, Input::new("a界".into()));
    e.event(Event::Key(Key::Left), phone).unwrap();
    for (size, key) in [
        (small, Key::Char('q')),
        (small, Key::Ctrl('c')),
        (phone, Key::Ctrl('c')),
        (phone, Key::Ctrl('c')),
    ] {
        e.event(Event::Key(key), size).unwrap();
        assert!(!e.quit && !e.dirty() && matches!(e.mode, Mode::Edit(..)));
    }
    e.event(Event::Key(Key::Char('雪')), phone).unwrap();
    let Mode::Edit(_, field) = &e.mode else {
        panic!("field discarded")
    };
    assert_eq!(field.value(), "a雪界");
    e.event(Event::Key(Key::Esc), phone).unwrap();
    assert!(matches!(e.mode, Mode::Canvas));
    e.event(Event::Key(Key::Ctrl('c')), phone).unwrap();
    assert!(!e.quit);
    e.event(Event::Key(Key::Char('q')), small).unwrap();
    assert!(e.quit);
}

#[test]
fn returning_from_variables_leaves_only_passive_cells_under_back() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"in","task":{"kind":"text_input","value":"sample"}},
        {"id":"out","task":{"kind":"shell","command":"cat","inputs":{"input":"text"}}}
    ],"edges":[{"from":"in.out","to":"out.input"}]}));
    e.selected = 1;
    for cols in 22..=180 {
        let v = view(cols);
        for count in [1, v.page() + 1] {
            let mut menu = Menu::new("Input variables");
            menu.instruction = Some(Input::new("pending 雪".into()));
            for _ in 0..count {
                menu.add(' ', "input", Action::Insert("input".into()));
            }
            e.menu(menu);
            assert!(footer(v).all(|p| !matches!(v.button_at(&e, p), Some(Action::Back))));
            let cells = (0..2).flat_map(|y| (0..6).map(move |x| (x, y)));
            for pt in cells.clone() {
                assert!(matches!(v.button_at(&e, pt), Some(Action::Back)));
            }
            e.action(Action::Back, v).unwrap();
            assert!(matches!(&e.mode, Mode::Edit(_, f) if f.value() == "pending 雪"));
            for pt in cells {
                assert!(v.button_at(&e, pt).is_none(), "{cols} {pt:?}");
            }
        }
    }
}

#[test]
fn finishing_a_draft_gesture_never_puts_save_or_run_under_it() {
    let mut e =
        editor(serde_json::from_slice(include_bytes!("../../../examples/triggers.json")).unwrap());
    for cols in 22..=180 {
        let v = view(cols);
        for phone in [true, false] {
            e.phone = phone;
            for op in ["Back", "Place", "Delete"] {
                match op {
                    "Back" => e.menu(Menu::new("Choices")),
                    "Place" => {
                        e.mode = Mode::Place {
                            node: e.graph().nodes[0].clone(),
                            moving: true,
                        }
                    }
                    "Delete" => e.selected_wire = Some(WireId::Edge(0)),
                    _ => unreachable!(),
                }
                let buttons: Vec<_> = footer(v)
                    .filter_map(|p| v.button_at(&e, p).map(|a| (p, a)))
                    .collect();
                let width = usize::from(cols);
                let split = if op == "Back" || width < 32 {
                    width / 4
                } else {
                    (width / 4).min(width / 2 - 10)
                };
                let end = if op == "Back" { width / 4 } else { width / 2 };
                assert_eq!(buttons.len(), 2 * end, "{op} at {cols}");
                for &((x, _), ref action) in &buttons {
                    if (x as usize) < split {
                        assert!(matches!(action, Action::Back));
                    } else {
                        assert!(matches!(
                            (op, action),
                            ("Place", Action::Place) | ("Delete", Action::Delete)
                        ));
                    }
                }
                e.escape();
                for (p, _) in buttons {
                    assert!(
                        !matches!(
                            v.button_at(&e, p),
                            Some(Action::Run | Action::Stop | Action::Save | Action::SaveQuit)
                        ),
                        "{op} on {cols} phone={phone} touches an effect at {p:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn choosing_another_file_or_quit_cannot_also_dispose_of_the_draft() {
    use browser::{Destination, File};
    use credential::Credential;
    let mut e =
        editor(serde_json::from_slice(include_bytes!("../../../examples/triggers.json")).unwrap());
    e.action(Action::FailurePolicy, screen()).unwrap();
    for cols in 22..=180 {
        let v = view(cols);
        for request in [
            Action::Quit,
            Action::File(File::Switch(Destination::Open("next.json".into()))),
            Action::Reload,
            Action::Credential(Credential::Delete),
        ] {
            let remove = matches!(request, Action::Credential(_));
            e.action(request, v).unwrap();
            for y in 0..i32::from(v.rows) {
                for x in 0..i32::from(cols) {
                    let at = v.button_at(&e, (x, y));
                    let correct = if y < 2 {
                        if x < i32::from(cols / 2) {
                            if remove {
                                matches!(at, Some(Action::Back))
                            } else {
                                matches!(
                                    at,
                                    Some(Action::SaveQuit | Action::File(File::SaveThen(_)))
                                )
                            }
                        } else if remove {
                            matches!(at, Some(Action::Credential(Credential::ConfirmDelete)))
                        } else {
                            matches!(
                                at,
                                Some(Action::Discard | Action::File(File::DiscardThen(_)))
                            )
                        }
                    } else if y >= v.bar() && x < i32::from(cols / 4) {
                        matches!(at, Some(Action::Back))
                    } else {
                        at.is_none()
                    };
                    assert!(correct, "decision at {x},{y} on {cols}");
                }
            }
            e.event(Event::Key(Key::Enter), v).unwrap();
            assert!(matches!(e.mode, Mode::Canvas));
            assert!(e.dirty() && !e.quit);
        }
    }
}

#[test]
fn a_finished_stop_target_is_inert_until_the_result_is_viewed() {
    let mut e =
        editor(serde_json::from_slice(include_bytes!("../../../examples/triggers.json")).unwrap());
    e.renderer = Renderer::Kitty;
    for cols in 22..=180 {
        let v = view(cols);
        e.live.unread = true;
        for x in i32::from(cols) - 6..i32::from(cols) {
            assert!(
                v.button_at(&e, (x, 0)).is_none(),
                "former Stop cell {x} at {cols}"
            );
        }
        let run = (i32::from(cols) - 1, v.bar());
        assert!(matches!(v.button_at(&e, run), Some(Action::Inspect)));
        e.action(Action::Inspect, v).unwrap();
        e.action(Action::Back, v).unwrap();
        assert!(matches!(v.button_at(&e, run), Some(Action::Run)));
        assert!(matches!(
            v.button_at(&e, (run.0, 0)),
            Some(Action::ToggleRenderer)
        ));
    }
}

#[test]
fn resuming_a_resized_review_never_confirms_the_original_choice() {
    let mut e =
        editor(serde_json::from_slice(include_bytes!("../../../examples/triggers.json")).unwrap());
    e.action(Action::FailurePolicy, screen()).unwrap();
    for cols in 22..=180 {
        let v = view(cols);
        for leaving in [true, false] {
            if leaving {
                e.action(Action::Quit, screen()).unwrap();
                e.event(Event::Key(Key::End), screen()).unwrap();
            } else {
                e.review(
                    "Remove?",
                    "inert".into(),
                    Some(runs::Decision::RemoveTrigger(0)),
                );
            }
            e.resized(v);
            let mut resume = Vec::new();
            for y in 0..i32::from(v.rows) {
                for x in 0..i32::from(cols) {
                    let action = v.button_at(&e, (x, y));
                    let width = (cols - 2).min(24);
                    let left = i32::from((cols - width) / 2);
                    if (2..4).contains(&y) && (left..left + i32::from(width)).contains(&x) {
                        assert!(matches!(action, Some(Action::Recheck)));
                        resume.push((x, y));
                    } else if y >= v.bar() && x < i32::from(cols / 4) {
                        assert!(matches!(action, Some(Action::Back)));
                    } else {
                        assert!(action.is_none());
                    }
                }
            }
            for key in [Key::Enter, Key::Char('s'), Key::Char('d'), Key::Char('y')] {
                e.event(Event::Key(key), v).unwrap();
                assert!(matches!(e.mode, Mode::Recheck(_)));
            }
            e.event(Event::Key(Key::Char('a')), v).unwrap();
            for xy in resume {
                assert!(v.button_at(&e, xy).is_none());
            }
            if leaving {
                assert!(matches!(&e.mode,Mode::Menu(m) if m.focus==0));
            } else {
                assert!(matches!(&e.mode,Mode::Review(r) if r.decision.is_some()));
            }
            e.cancel(v);
            assert!(e.dirty() && !e.quit);
        }
    }
}
