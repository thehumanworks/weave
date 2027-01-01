use super::*;
use serde_json::json;
use weave::document::parse;
mod starters;
mod touch;

fn editor(value: serde_json::Value) -> Editor {
    let graph = parse(&serde_json::to_vec(&value).unwrap()).unwrap();
    Editor::load(Document::create(Path::new("unused.json"), graph), 4).unwrap()
}

fn screen() -> View {
    View::new(Size {
        cols: 38,
        rows: 20,
        pixel_width: 0,
        pixel_height: 0,
    })
}

#[test]
fn same_spelling_on_opposite_ports_does_not_redirect_a_wire() {
    let e = editor(json!({"version":1,"nodes":[
        {"id":"out","task":{"kind":"shell","command":"echo value"}},
        {"id":"mid","task":{"kind":"shell","command":"cat","inputs":{"out":"text"}}},
        {"id":"end","task":{"kind":"shell","command":"cat","inputs":{"mid":"text"}}}
    ],"edges":[{"from":"out.out","to":"mid.out"},{"from":"mid.out","to":"end.mid"}]}));
    let (scene, nodes) = e.scene(screen());
    let i = nodes.iter().position(|n| n.id == "mid").unwrap();
    let middle = &scene.cards[i];
    assert_eq!(scene.wires[0].points.last(), Some(&middle.ports[1]));
    assert_eq!(scene.wires[1].points[0], middle.ports[0]);
    assert_ne!(middle.ports[0], middle.ports[1]);
}

#[test]
fn a_label_tap_cannot_fall_through_to_another_free_port() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"source","task":{"kind":"shell","command":"true"}},
        {"id":"sink","task":{"kind":"shell","command":"cat","inputs":{"abc":"text","def":"text"}},"position":{"x":3,"y":12}}
    ],"edges":[{"from":"source.out","to":"sink.def"}]}));
    let hit = e.hit(screen(), (7, 16)).unwrap();
    assert!(matches!(hit, Hit::Input(1, 1)));
    assert!(e.wire_hit(Hit::Output(0, 0), hit, screen()).is_err());
    assert_eq!(e.graph().edges.len(), 1);
    assert!(!e.dirty());
}

#[test]
fn rejected_edit_keeps_undo_save_and_redo_available() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"step","task":{"kind":"shell","command":"true"}}
    ],"edges":[]}));
    let original = e.graph().clone();
    e.move_node(0, pos(85, 2), screen()).unwrap();
    e.mode = Mode::Edit(Field::Instruction, Input::new("x".repeat(8 * 1024 * 1024)));
    let err = e.action(Action::Apply, screen()).unwrap_err();
    assert!(err.to_string().contains("8 MiB"));
    e.cancel(screen());
    assert!(e.dirty());
    e.action(Action::Undo, screen()).unwrap();
    assert!(!e.dirty());
    assert_eq!(*e.graph(), original);
    e.action(Action::Redo, screen()).unwrap();
    assert_eq!(e.graph().nodes[0].position, Some(pos(85, 2)));
    assert!(weave::document::encode(e.graph()).is_ok());
}

#[test]
fn touching_another_output_never_invents_an_input() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"one","task":{"kind":"shell","command":"true"}},
        {"id":"two","task":{"kind":"shell","command":"true"}}
    ],"edges":[]}));
    assert!(
        e.wire_hit(Hit::Output(0, 0), Hit::Output(1, 0), screen())
            .is_err()
    );
    assert!(!e.dirty());
}

#[test]
fn cancelled_taps_do_not_commit_pending_placements_or_wires() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"one","task":{"kind":"shell","command":"true"},"position":{"x":0,"y":0}},
        {"id":"two","task":{"kind":"shell","command":"true"},"position":{"x":0,"y":8}}
    ],"edges":[]}));
    let v = screen();
    e.mode = Mode::Wire {
        from: Hit::Output(0, 0),
        tip: None,
    };
    e.mouse(Mouse::Down, (0, 11), v).unwrap();
    e.mouse(Mouse::Drag, (27, 14), v).unwrap();
    e.mouse(Mouse::Up, (27, 14), v).unwrap();
    assert!(!e.dirty());
    assert!(matches!(e.mode, Mode::Wire { .. }));
    e.mode = Mode::Place {
        node: e.graph().nodes[0].clone(),
        moving: true,
    };
    e.mouse(Mouse::Down, (20, 10), v).unwrap();
    e.mouse(Mouse::Drag, (20, 19), v).unwrap();
    e.mouse(Mouse::Up, (20, 19), v).unwrap();
    assert!(!e.dirty());
    assert!(matches!(e.mode, Mode::Place { .. }));
    e.mouse(Mouse::Down, (20, 10), v).unwrap();
    assert!(!e.dirty());
    e.mouse(Mouse::Up, (20, 10), v).unwrap();
    assert!(e.dirty());
}

#[test]
fn two_reviewers_do_not_share_a_vertical_line_into_a_join() {
    let e = editor(json!({"version":1,"nodes":[
        {"id":"low","task":{"kind":"shell","command":"true"},"position":{"x":7,"y":8}},
        {"id":"high","task":{"kind":"shell","command":"true"},"position":{"x":30,"y":1}},
        {"id":"join","task":{"kind":"shell","command":"cat","inputs":{"a":"text","b":"text"}},"position":{"x":57,"y":3}}
    ],"edges":[{"from":"low.out","to":"join.a"},{"from":"high.out","to":"join.b"}]}));
    let (scene, _) = e.scene(screen());
    let [low, high] = &scene.wires[..] else {
        panic!()
    };
    assert_eq!(low.points.last(), Some(&(57, 5)));
    assert_eq!(high.points.last(), Some(&(57, 7)));
    assert_ne!(low.points[1].0, high.points[1].0);
}

#[test]
fn policy_and_hook_survive_edits_history_and_reuse() {
    use weave::model::OnFailure;

    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"ask","task":{"kind":"claude","prompt":"check"}}
    ],"edges":[]}));
    let v = screen();
    keys(&mut e, "ebundo\n beemore\nep\n");
    assert_eq!(e.graph().on_failure, OnFailure::Rollback);
    assert_eq!(e.graph().definitions["ask_preset"].inputs().len(), 0);
    let saved = serde_json::to_value(e.graph()).unwrap();
    assert_eq!(saved["definitions"]["ask_preset"]["compensate"], "undo");
    assert_eq!(saved["nodes"][0]["task"]["prompt"], "checkmore");
    keys(&mut e, "eb");
    e.action(Action::Clear, v).unwrap();
    keys(&mut e, "\n");
    let Task::Primitive(p) = &e.selected().unwrap().task else {
        panic!()
    };
    assert!(p.compensate().is_none());
    keys(&mut e, "z");
    assert_eq!(saved, serde_json::to_value(e.graph()).unwrap());
}

#[test]
fn uncertain_effect_needs_typed_confirmation_even_after_apply() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"charge","task":{"kind":"shell","command":"true"}}
    ],"edges":[]}));
    let mut v = screen();
    v.cols = 22;
    v.rows = 9;
    let apply = (7, 7);
    e.review_outcome("charge".into(), runs::Check::Forward);
    assert!(matches!(v.button_at(&e, apply), Some(Action::Confirm)));
    assert!(matches!(v.button_at(&e, (20, 7)), Some(Action::Scroll(_))));
    // Swiping away and back must not accept a proposal.
    e.mouse(Mouse::Down, apply, v).unwrap();
    e.mouse(Mouse::Drag, (0, 0), v).unwrap();
    e.mouse(Mouse::Up, apply, v).unwrap();
    assert!(matches!(e.mode, Mode::Review(_)));
    e.mouse(Mouse::Down, apply, v).unwrap();
    e.mouse(Mouse::Up, apply, v).unwrap();
    assert!(matches!(e.mode, Mode::Edit(Field::Resolve { .. }, _)));
    assert!(e.action(Action::Apply, v).is_err());
    e.event(Event::Paste("undone".into()), v).unwrap();
    assert!(e.action(Action::Apply, v).is_err());
    e.event(Event::Key(Key::Esc), v).unwrap();
    assert!(!e.live.running() && !e.dirty());
}

#[test]
fn a_repeated_confirmation_tap_never_saves_or_starts_a_run() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"charge","task":{"kind":"shell","command":"true"}}
    ],"edges":[]}));
    for cols in 22..=180 {
        let mut v = screen();
        v.cols = cols;
        for phone in [true, false] {
            e.phone = phone;
            for field in [
                None,
                Some(Field::Resolve {
                    step: "charge".into(),
                    check: runs::Check::Rollback,
                }),
                Some(Field::Text),
                Some(Field::Workflow(browser::PathField::Open)),
            ] {
                if let Some(field) = field {
                    e.mode = Mode::Edit(field, Input::new(String::new()));
                } else {
                    e.review_outcome("charge".into(), runs::Check::Forward);
                }
                let apply: Vec<_> = (0..i32::from(cols))
                    .map(|x| (x, v.bar()))
                    .filter(|&point| {
                        matches!(
                            v.button_at(&e, point),
                            Some(Action::Confirm | Action::Apply)
                        )
                    })
                    .collect();
                assert!(apply.len() >= 5);
                e.escape();
                for point in apply {
                    assert!(
                        !matches!(
                            v.button_at(&e, point),
                            Some(Action::Save | Action::Run | Action::Stop)
                        ),
                        "{cols} {phone} {point:?}"
                    );
                }
            }
        }
    }
}

fn instruction(e: &Editor) -> (&str, bool) {
    let Task::Primitive(p) = &e.selected().unwrap().task else {
        panic!()
    };
    (p.instruction(), p.is_template())
}

#[test]
fn wiring_prefills_only_the_default_and_undo_restores_the_single_input() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"shell","task":{"kind":"shell","command":"ls -la"}},
        {"id":"other","task":{"kind":"shell","command":"echo other"}},
        {"id":"sink","task":{"kind":"shell","command":"cat"}}
    ],"edges":[]}));
    let v = screen();
    e.wire_hit(Hit::Output(0, 0), Hit::Card(2), v).unwrap();
    assert_eq!(instruction(&e), ("{{shell.out}}", true));
    assert!(e.message.contains("{{shell.out}}"));
    e.wire_hit(Hit::Output(1, 0), Hit::Card(2), v).unwrap();
    assert_eq!(instruction(&e), ("cat", false));
    assert!(e.message.contains("JSON"));
    e.action(Action::Undo, v).unwrap();
    assert_eq!(instruction(&e), ("{{shell.out}}", true));

    // A disconnected variable is gone. Reconnecting creates a fresh alias.
    e.action(Action::Cut(WireId::Edge(0)), v).unwrap();
    assert_eq!(instruction(&e), ("cat", false));
    e.graph().validate().unwrap();
    e.wire_hit(Hit::Output(1, 0), Hit::Input(2, 0), v).unwrap();
    assert_eq!(instruction(&e), ("{{other.out}}", true));
    assert_eq!(e.graph().edges[0].to, "sink.other");
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.event(Event::Paste(" > test.txt".into()), v).unwrap();
    e.action(Action::Apply, v).unwrap();
    e.wire_hit(Hit::Output(1, 0), Hit::Card(2), v).unwrap();
    assert_eq!(instruction(&e), ("{{other.out}} > test.txt", true));
    for key in [
        Key::Char('e'),
        Key::Char('e'),
        Key::Tab,
        Key::Down,
        Key::Enter,
        Key::Enter,
    ] {
        e.event(Event::Key(key), v).unwrap();
    }
    assert_eq!(
        instruction(&e),
        ("{{other.out}} {{other_2.out}} > test.txt", true)
    );
}

#[test]
fn prompt_variables_keep_the_caret_and_only_offer_wired_local_names() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"source","task":{"kind":"shell","command":"echo note"}},
        {"id":"ask","task":{"kind":"codex","prompt":"Review 🧩","inputs":{"local":"text","empty":"text"}}}
    ],"edges":[]}));
    let v = View::new(Size {
        cols: 22,
        rows: 9,
        pixel_width: 0,
        pixel_height: 0,
    });
    e.wire_hit(Hit::Output(0, 0), Hit::Input(1, 1), v).unwrap();
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.event(Event::Key(Key::Left), v).unwrap();
    e.event(Event::Paste("this ".into()), v).unwrap();
    e.event(Event::Key(Key::Tab), v).unwrap();
    let Mode::Menu(menu) = &e.mode else { panic!() };
    assert_eq!(menu.items.len(), 1);
    assert_eq!(menu.items[0].1, "{{local.out}}");
    e.event(Event::Key(Key::Esc), v).unwrap();
    // Vars, the single wired local variable, then Apply.
    for point in [(20, 7), (4, 2), (7, 8)] {
        e.mouse(Mouse::Down, point, v).unwrap();
        e.mouse(Mouse::Up, point, v).unwrap();
    }
    assert_eq!(instruction(&e), ("Review this {{local.out}}🧩", true));
    e.action(Action::Undo, v).unwrap();
    assert_eq!(instruction(&e), ("Review 🧩", false));
}

#[test]
fn unchanged_legacy_tokens_remain_literal_and_manual_edits_enable_templates() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"source","task":{"kind":"shell","command":"echo note"}},
        {"id":"sink","task":{"kind":"shell","command":"{{source.out}}"}}
    ],"edges":[]}));
    let v = screen();
    e.wire_hit(Hit::Output(0, 0), Hit::Card(1), v).unwrap();
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.action(Action::Apply, v).unwrap();
    assert_eq!(instruction(&e), ("{{source.out}}", false));
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.action(Action::Clear, v).unwrap();
    e.event(Event::Key(Key::Tab), v).unwrap();
    e.event(Event::Key(Key::Enter), v).unwrap();
    e.action(Action::Apply, v).unwrap();
    assert_eq!(instruction(&e), ("{{source.out}}", true));
    e.action(Action::Undo, v).unwrap();
    assert_eq!(instruction(&e), ("{{source.out}}", false));
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.event(Event::Paste(" | sort".into()), v).unwrap();
    e.action(Action::Apply, v).unwrap();
    assert_eq!(instruction(&e), ("{{source.out}} | sort", true));
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.action(Action::Clear, v).unwrap();
    e.event(Event::Paste("sort".into()), v).unwrap();
    e.action(Action::Apply, v).unwrap();
    assert_eq!(instruction(&e), ("sort", false));
}

fn keys(e: &mut Editor, text: &str) {
    for ch in text.chars() {
        let key = match ch {
            '\n' => Key::Enter,
            '\t' => Key::Tab,
            '\x15' => Key::Ctrl('u'),
            _ => Key::Char(ch),
        };
        e.event(Event::Key(key), screen()).unwrap();
    }
}

#[test]
fn native_inputs_preserve_literal_bytes_and_reject_invalid_objects_in_place() {
    let mut e = editor(json!({"version":1,"nodes":[],"edges":[]}));
    let text = "  {{never.out}}\r\n\n\t🌈  ";
    keys(&mut e, "ait\nee");
    e.event(Event::Paste(text.into()), screen()).unwrap();
    keys(&mut e, "\n");
    assert_eq!(instruction(&e), (text, false));
    keys(&mut e, "aij\nee");
    for bad in ["[]", r#"{"key":1,"key":2}"#] {
        keys(&mut e, "\x15");
        e.event(Event::Paste(bad.into()), screen()).unwrap();
        assert!(e.event(Event::Key(Key::Enter), screen()).is_err());
        assert!(matches!(&e.mode, Mode::Edit(Field::Object, input) if input.value() == bad));
        assert_eq!(instruction(&e), ("{}", false));
    }
    let object = r#"{"value":[123456789012345678901234567890],"kind":"{{a.out}}"}"#;
    keys(&mut e, "\x15");
    e.event(Event::Paste(object.into()), screen()).unwrap();
    keys(&mut e, "\nzy");
    assert_eq!(instruction(&e), (object, false));
    assert_eq!(parse(&e.current).unwrap(), *e.graph());
    assert!(e.targets(Hit::Output(1, 0)).is_err());
    assert!(
        e.wire_hit(Hit::Output(1, 0), Hit::Card(0), screen())
            .is_err()
    );
    for node in &e.graph().nodes {
        let p = node.position.unwrap();
        assert!(matches!(
            e.hit(screen(), (p.x, p.y + 2)),
            Some(Hit::Card(_))
        ));
    }
    assert!(e.scene(screen()).0.cards.iter().all(|c| c.ports.len() == 1));
    e.mode = Mode::Wire {
        from: Hit::Output(1, 0),
        tip: None,
    };
    let source = e.graph().nodes[0].position.unwrap();
    assert_eq!(e.hit(screen(), (source.x, source.y + 2)), None);
}

#[test]
fn output_path_changes_clear_overwrite_permission() {
    let mut e = editor(json!({"version":1,"nodes":[],"edges":[]}));
    for kind in ["aot", "aoj", "aof"] {
        keys(&mut e, kind);
        keys(&mut e, "\n");
        if kind != "aof" {
            assert!(e.action(Action::Overwrite, screen()).is_err());
        }
        keys(&mut e, "ee\x15first\newe");
        let Mode::Menu(menu) = &e.mode else { panic!() };
        assert!(!menu.items.iter().any(|(k, _, _)| *k == 'i'));
        assert!(
            menu.items
                .iter()
                .any(|(_, name, _)| name == "Overwrite · on")
        );
        keys(&mut e, "e\x15second\n");
        let Task::Primitive(p) = &e.selected().unwrap().task else {
            panic!()
        };
        assert_eq!(p.destination(), Some("second"));
        assert!(!p.overwrite());
        assert_eq!(p.inputs()["in"], p.output());
        keys(&mut e, "ewee\x15");
        if kind == "aof" {
            assert!(e.event(Event::Key(Key::Enter), screen()).is_err());
            e.cancel(screen());
        } else {
            keys(&mut e, "\n");
            assert!(e.action(Action::Overwrite, screen()).is_err());
            assert_eq!(instruction(&e), ("", false));
        }
    }
    keys(&mut e, "ebcleanup\net\x15123\n");
    let Task::Primitive(p) = &e.selected().unwrap().task else {
        panic!()
    };
    assert_eq!(p.compensate(), Some("cleanup"));
    assert_eq!(p.timeout_ms(), Some(123));
    assert!(p.overwrite());
    keys(&mut e, "aof\n");
    let path = instruction(&e).0.to_owned();
    keys(&mut e, "en\x15renamed\naof\n");
    assert_ne!(instruction(&e).0, path);
}

#[test]
fn media_wiring_respects_types_and_selects_streams_for_default_shell() {
    use weave::model::DataType;
    let mut e = editor(json!({"version":1,"nodes":[],"edges":[]}));
    keys(&mut e, "aif\nefvaif\nefiaof\nac\n");
    assert!(e.targets(Hit::Output(0, 0)).is_err());
    for index in [1, 2, 3] {
        assert!(
            e.wire_hit(Hit::Output(0, 0), Hit::Card(index), screen())
                .is_err()
        );
    }
    keys(&mut e, "as\n");
    e.targets(Hit::Output(0, 0)).unwrap();
    let Mode::Menu(menu) = &e.mode else { panic!() };
    assert_eq!(menu.items.len(), 1);
    keys(&mut e, "\n");
    assert_eq!(e.draft.outputs["shell"], DataType::Video);
    e.wire_hit(Hit::Output(1, 0), Hit::Card(4), screen())
        .unwrap();
    assert_eq!(
        instruction(&e),
        ("{{file_input.out}} {{file_input_2.out}}", true)
    );
    keys(&mut e, "ee | cat\n");
    e.wire_hit(Hit::Output(1, 0), Hit::Card(4), screen())
        .unwrap();
    assert!(e.message.starts_with("unselected e e → Vars"));
    e.pick(2, screen());
    keys(&mut e, "efv");
    e.wire_hit(Hit::Output(4, 0), Hit::Card(2), screen())
        .unwrap();
    assert_eq!(e.graph().edges.last().unwrap().to, "file_output.in");
    assert!(
        e.wire_hit(Hit::Output(0, 0), Hit::Card(2), screen())
            .is_err()
    );
    assert!(
        e.action(Action::SetFormat(DataType::Image), screen())
            .is_err()
    );
    assert!(e.graph().validate().is_ok());
    keys(&mut e, "as\neoe");
    assert_eq!(e.draft.outputs["shell_2"], DataType::Json);
    keys(&mut e, "oefa");
    assert_eq!(e.draft.outputs["shell_2"], DataType::Audio);
}

#[test]
fn phone_palette_drag_and_port_taps_wire_a_single_fixed_input() {
    let mut e = editor(json!({"version":1,"nodes":[],"edges":[]}));
    let v = screen();
    e.fit(v);
    let tap = |e: &mut Editor, point| {
        e.mouse(Mouse::Down, point, v).unwrap();
        e.mouse(Mouse::Up, point, v).unwrap();
    };
    for (row, point) in [(12, (16, 4)), (14, (16, 12))] {
        tap(&mut e, (2, 18)); // Add
        tap(&mut e, (8, row)); // Inputs or Outputs
        e.mouse(Mouse::Down, (8, 4), v).unwrap(); // JSON
        e.mouse(Mouse::Drag, point, v).unwrap();
        e.mouse(Mouse::Up, point, v).unwrap();
    }
    tap(&mut e, (26, 4));
    tap(&mut e, (5, 12));
    assert_eq!(
        e.graph().edges,
        [weave::model::Edge::new("json_input", "json_output", "in")]
    );
    assert!(e.graph().validate().is_ok());
    assert!(e.targets(Hit::Output(0, 0)).is_err());
}

#[test]
fn other_template_syntax_and_unchanged_literal_names_remain_data() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"source","task":{"kind":"shell","command":"echo note"}},
        {"id":"sink","task":{"kind":"shell","command":"cat"}},
        {"id":"ask","task":{"kind":"claude","prompt":"Explain the literal {{source.out}}"}}
    ],"edges":[]}));
    let v = screen();
    e.wire_hit(Hit::Output(0, 0), Hit::Card(1), v).unwrap();
    assert_eq!(instruction(&e), ("{{source.out}}", true));
    let command = "docker inspect -f '{{.State.Running}}' some | cat";
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.action(Action::Clear, v).unwrap();
    e.event(Event::Paste(command.into()), v).unwrap();
    e.action(Action::Apply, v).unwrap();
    assert_eq!(instruction(&e), (command, false));
    e.wire_hit(Hit::Output(0, 0), Hit::Card(2), v).unwrap();
    e.action(Action::Field(Field::Instruction), v).unwrap();
    e.event(Event::Paste(".".into()), v).unwrap();
    e.action(Action::Apply, v).unwrap();
    assert_eq!(
        instruction(&e),
        ("Explain the literal {{source.out}}.", false)
    );
}

#[test]
fn a_broken_starter_must_never_become_shell_source() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"source","task":{"kind":"shell","command":"echo note"}},
        {"id":"sink","task":{"kind":"shell","command":"cat"}}
    ],"edges":[]}));
    let v = screen();
    e.wire_hit(Hit::Output(0, 0), Hit::Card(1), v).unwrap();
    for malformed in [
        "{{source.out} > old",
        "{{source.ou}} > old",
        "{source.out}} > old",
        "{{source.out > old",
        "{{ > old",
    ] {
        keys(&mut e, "ee\x15");
        e.event(Event::Paste(malformed.into()), v).unwrap();
        assert!(
            e.event(Event::Key(Key::Enter), v).is_err(),
            "accepted {malformed:?}"
        );
        assert_eq!(instruction(&e), ("{{source.out}}", true));
        e.cancel(v);
    }
    keys(&mut e, "ee\x15cat > result\n");
    assert_eq!(instruction(&e), ("cat > result", false));
}

#[test]
fn typing_a_broken_variable_into_a_custom_command_does_not_arm_a_redirect() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"shell","task":{"kind":"shell","command":"ls -la"}},
        {"id":"save","task":{"kind":"shell","inputs":{"shell":"text"},"command":"jq -r .shell > test.txt"}}
    ],"edges":[{"from":"shell.out","to":"save.shell"}]}));
    keys(&mut e, "\t");
    for typo in [
        "{{shell.out} > test.txt",
        " {{shell.ou}} > test.txt",
        "{shell.out}} > test.txt",
    ] {
        keys(&mut e, "ee\x15");
        e.event(Event::Paste(typo.into()), screen()).unwrap();
        assert!(e.event(Event::Key(Key::Enter), screen()).is_err(), "{typo}");
        assert_eq!(instruction(&e), ("jq -r .shell > test.txt", false));
        e.cancel(screen());
    }
    keys(&mut e, "ee\x15{{shell.out}} > test.txt\n");
    assert_eq!(instruction(&e), ("{{shell.out}} > test.txt", true));
}

#[test]
fn writer_presets_can_be_detached_and_retargeted_before_validation() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"a","task":{"kind":"text_input","value":"test"}},
        {"id":"first","task":{"kind":"text_output","path":"./weave-file_output"}}
    ],"edges":[{"from":"a.out","to":"first.in"}],"definitions":{
        "out":{"kind":"file_output","path":"weave-file_output","overwrite":true}
    }}));
    let v = screen();
    keys(&mut e, "aof\n");
    assert_ne!(instruction(&e).0, "weave-file_output");
    e.action(Action::Delete, v).unwrap();
    e.action(Action::Create("@out".into()), v).unwrap();
    e.action(Action::Place, v).unwrap();
    assert!(e.message.contains("Detach"));
    e.wire_hit(Hit::Output(0, 0), Hit::Card(2), v).unwrap();
    let graph = parse(&e.current).unwrap();
    assert!(graph.draft().is_ok());
    assert!(
        graph
            .validate()
            .unwrap_err()
            .to_string()
            .contains("multiple writers")
    );
    keys(&mut e, "eee\x15unique.txt\n");
    let Task::Primitive(p) = &e.selected().unwrap().task else {
        panic!()
    };
    assert_eq!(p.destination(), Some("unique.txt"));
    assert!(!p.overwrite());
    e.graph().validate().unwrap();
}

#[test]
fn pan_focus_and_jump_are_view_only_and_bad_numbers_leave_selection_unchanged() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"last","task":{"kind":"shell","command":"true"},"position":{"x":5,"y":20}},
        {"id":"first","task":{"kind":"shell","command":"true"},"position":{"x":80,"y":-30}}
    ],"edges":[]}));
    let v = screen();
    keys(&mut e, "#2\n");
    assert_eq!(e.selected, 1);
    let focused = e.camera;
    assert_eq!(focused, pos(72, -35));
    e.mouse(Mouse::ScrollLeft, (0, 2), v).unwrap();
    e.mouse(Mouse::ScrollDown, (0, 2), v).unwrap();
    assert_eq!(e.camera, pos(68, -32));
    keys(&mut e, "F");
    assert_eq!(e.camera, focused);
    for value in ["0", "3", "-1", "18446744073709551616"] {
        keys(&mut e, "#");
        e.event(Event::Paste(value.into()), v).unwrap();
        assert!(e.event(Event::Key(Key::Enter), v).is_err());
        assert_eq!(e.selected, 1);
        assert_eq!(e.camera, focused);
        e.cancel(v);
    }
    let v = View::new(Size {
        cols: 22,
        rows: 9,
        pixel_width: 0,
        pixel_height: 0,
    });
    e.action(Action::Pan, v).unwrap();
    for (x, y) in [(21, 8), (10, 7), (1, 7)] {
        e.mouse(Mouse::Down, (x, y), v).unwrap();
        e.mouse(Mouse::Up, (x, y), v).unwrap();
    }
    assert_eq!(e.camera, pos(76, -37));
    assert!(matches!(e.mode, Mode::Canvas));
    // A wheel gesture while pressing a button cancels the pending tap.
    e.mouse(Mouse::Down, (1, 7), v).unwrap();
    e.mouse(Mouse::ScrollRight, (1, 7), v).unwrap();
    e.mouse(Mouse::Up, (1, 7), v).unwrap();
    assert!(matches!(e.mode, Mode::Canvas));
    assert!(!e.dirty() && e.undo.is_empty());
}

#[test]
fn reverse_drag_tap_and_keyboard_wire_the_same_named_input() {
    let original = json!({"version":1,"nodes":[
        {"id":"src","task":{"kind":"shell","command":"true"},"position":{"x":0,"y":0}},
        {"id":"sink","task":{"kind":"shell","command":"cat","inputs":{"first":"text","second":"text"}},"position":{"x":0,"y":7}}
    ],"edges":[]});
    let v = screen();
    let input = (4, 12);
    let output = (18, 3);
    for gesture in ["drag", "tap", "keyboard", "picker"] {
        let mut e = editor(original.clone());
        assert_eq!(e.hit(screen(), (3, 1)), Some(Hit::Card(0)));
        assert_eq!(e.hit(screen(), (2, 8)), Some(Hit::Card(1)));
        if gesture == "keyboard" {
            keys(&mut e, "\tW\t\n\n");
        } else {
            e.mouse(Mouse::Down, input, v).unwrap();
            if gesture == "drag" {
                e.mouse(Mouse::Drag, output, v).unwrap();
                let (scene, _) = e.scene(screen());
                assert_eq!(scene.wires[0].points.last(), Some(&(0, 11)));
                e.mouse(Mouse::Up, output, v).unwrap();
            } else {
                e.mouse(Mouse::Up, input, v).unwrap();
                let taps = if gesture == "picker" {
                    vec![(27, 18), (4, 2)]
                } else {
                    vec![output]
                };
                for point in taps {
                    e.mouse(Mouse::Down, point, v).unwrap();
                    e.mouse(Mouse::Up, point, v).unwrap();
                }
            }
        }
        assert_eq!(
            e.graph().edges,
            [weave::model::Edge::new("src", "sink", "second")],
            "{gesture}"
        );
        assert_eq!(e.undo.len(), 1);
        e.mouse(Mouse::Down, input, v).unwrap();
        e.mouse(Mouse::Up, input, v).unwrap();
        assert_eq!(e.selected_wire, Some(WireId::Edge(0)));
        assert_eq!(e.undo.len(), 1);
        keys(&mut e, "z");
        assert!(!e.dirty());
    }
}

#[test]
fn tapping_a_shared_wire_cycles_branches_and_deletes_only_the_selected_one() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"src","position":{"x":0,"y":4},"task":{"kind":"text_input","value":"a"}},
        {"id":"a","position":{"x":32,"y":0},"task":{"kind":"shell","command":"cat","inputs":{"src":"text"}}},
        {"id":"b","position":{"x":32,"y":9},"task":{"kind":"shell","command":"cat","inputs":{"src":"text"}}}
    ],"edges":[{"from":"src.out","to":"a.src"},{"from":"src.out","to":"b.src"}]}));
    let v = screen();
    e.camera = pos(4, 1);
    let (x, y) = e.scene(v).0.wires[0].points[0];
    let point = (x + 1, y + v.y);
    for i in [0, 1] {
        e.mouse(Mouse::Down, point, v).unwrap();
        e.mouse(Mouse::Up, point, v).unwrap();
        assert_eq!(e.selected_wire, Some(WireId::Edge(i)));
        let scene = e.scene(v).0;
        assert_eq!(scene.wires[i].color, view::ACCENT);
        assert_eq!(scene.wires[1 - i].color, view::MUTED);
    }
    assert!(!e.dirty());
    e.event(Event::Key(Key::Delete), v).unwrap();
    assert_eq!(e.graph().nodes.len(), 3);
    assert_eq!(
        e.graph().edges,
        [weave::model::Edge::new("src", "a", "src")]
    );
    assert_eq!(e.selected_wire, None);
    e.graph().validate().unwrap();
    keys(&mut e, "z");
    assert!(!e.dirty());
    keys(&mut e, "x");
    e.event(Event::Key(Key::Backspace), v).unwrap();
    assert_eq!(
        e.graph().edges,
        [weave::model::Edge::new("src", "b", "src")]
    );
    e.graph().validate().unwrap();
}

#[test]
fn deleting_a_producer_prunes_all_its_bindings_and_only_active_references() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"gone","task":{"kind":"text_input","value":"x"}},
        {"id":"keep","task":{"kind":"text_input","value":"y"}},
        {"id":"a","task":{"kind":"claude","prompt":"Use {{x.out}}{{y.out}}{{x.out}}","template":true,"inputs":{"x":"text","y":"text"}}},
        {"id":"b","task":{"kind":"shell","command":"{{x.out}} | sort","template":true,"inputs":{"x":"text"}}},
        {"id":"c","task":{"kind":"join","inputs":{"x":"text","y":"text"}}},
        {"id":"literal","task":{"kind":"pi","prompt":"Literal {{x.out}}","inputs":{"x":"text"}}},
        {"id":"preset","task":{"use":"agent"}}
    ],"definitions":{"agent":{"kind":"codex","prompt":"{{x.out}}","template":true,"inputs":{"x":"text"}}},
    "edges":[{"from":"gone.out","to":"a.x"},{"from":"keep.out","to":"a.y"},
             {"from":"gone.out","to":"b.x"},{"from":"gone.out","to":"c.x"},
             {"from":"keep.out","to":"c.y"},{"from":"gone.out","to":"literal.x"},
             {"from":"gone.out","to":"preset.x"}]}));
    let before = e.graph().clone();
    keys(&mut e, "d");
    let graph = e.graph();
    let task = |id| graph.primitive(&graph.node(id).unwrap().task).unwrap();
    assert_eq!(task("a").instruction(), "Use {{y.out}}");
    assert!(task("a").is_template());
    assert_eq!(task("b").instruction(), "cat | sort");
    assert!(!task("b").is_template());
    assert_eq!(task("c").inputs().len(), 1);
    assert_eq!(task("literal").instruction(), "Literal {{x.out}}");
    assert!(!task("literal").is_template());
    assert!(task("preset").inputs().is_empty());
    assert_eq!(graph.definitions, before.definitions);
    parse(&e.current).unwrap().validate().unwrap();
    keys(&mut e, "z");
    assert_eq!(e.graph(), &before);
    keys(&mut e, "y");
    e.graph().validate().unwrap();
}

#[test]
fn required_fixed_ports_and_unrelated_unwired_inputs_remain_required() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"source","task":{"kind":"text_input","value":"test"}},
        {"id":"show","task":{"kind":"text_output"}},
        {"id":"shell","task":{"kind":"shell","command":"cat","inputs":{"manual":"text","data":"text"}}}
    ],"edges":[{"from":"source.out","to":"show.in"},{"from":"source.out","to":"shell.data"}]}));
    keys(&mut e, "d");
    e.draft.missing.sort();
    assert_eq!(e.draft.missing, ["shell.manual", "show.in"]);
}

#[test]
fn service_tier_follows_the_selected_codex_model() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"ask","task":{"kind":"codex","prompt":"Review."}}
    ],"edges":[]}));
    let saved = |e: &Editor| {
        let file: serde_json::Value = serde_json::from_slice(&e.current).unwrap();
        file["nodes"][0]["task"].clone()
    };
    let has_selector = |e: &Editor| {
        let Mode::Menu(m) = &e.mode else { panic!() };
        m.items
            .iter()
            .any(|(_, label, _)| label.starts_with("Service tier"))
    };
    keys(&mut e, "e");
    assert!(!has_selector(&e));
    keys(&mut e, "mgpt-6.2-sol\ne");
    assert!(has_selector(&e));
    keys(&mut e, "s");
    let Mode::Menu(menu) = &e.mode else { panic!() };
    assert_eq!(menu.focus, 0);
    assert_eq!(menu.items[1].1, "Standard");
    assert_eq!(menu.items[2].1, "Fast");
    keys(&mut e, "f");
    assert_eq!(saved(&e)["service_tier"], "fast");
    keys(&mut e, "es");
    let Mode::Menu(menu) = &e.mode else { panic!() };
    assert_eq!(menu.focus, 2);
    keys(&mut e, "s");
    assert_eq!(saved(&e)["service_tier"], "standard");
    keys(&mut e, "esd");
    assert!(saved(&e).get("service_tier").is_none());
    keys(&mut e, "esfem\x15gpt-6.3-astra\ne");
    assert!(has_selector(&e));
    assert!(saved(&e).get("service_tier").is_none());
    keys(&mut e, "sfem\x15gpt-6.3-astra-custom\ne");
    assert!(!has_selector(&e));
    assert!(saved(&e).get("service_tier").is_none());
    for kind in ["claude", "pi"] {
        let mut other = editor(json!({"version":1,"nodes":[
            {"id":"ask","task":{"kind":kind,"model":"gpt-6.2-sol","prompt":"Review."}}
        ],"edges":[]}));
        keys(&mut other, "e");
        assert!(!has_selector(&other));
    }
}

#[test]
fn effort_and_timeout_are_optional_and_editable_per_agent() {
    for kind in ["pi", "codex", "claude"] {
        let mut e = editor(json!({"version":1,"nodes":[
            {"id":"ask","task":{"kind":kind,"prompt":"Review."}}
        ],"edges":[]}));
        keys(&mut e, "et");
        assert!(matches!(&e.mode, Mode::Edit(Field::Timeout, input) if input.value().is_empty()));
        keys(&mut e, "900000\ner");
        let Mode::Menu(menu) = &e.mode else { panic!() };
        assert_eq!(menu.focus, 0);
        let key = menu
            .items
            .iter()
            .find(|(_, name, _)| name == "high")
            .unwrap()
            .0;
        e.event(Event::Key(Key::Char(key)), screen()).unwrap();
        let saved = parse(&e.current).unwrap();
        let task = saved.primitive(&saved.nodes[0].task).unwrap();
        assert_eq!(task.effort(), Some("high"));
        assert_eq!(task.timeout_ms(), Some(900000));
        keys(&mut e, "erdet\x15\n");
        assert!(!e.dirty());
    }
}

#[test]
fn named_ports_use_the_same_order_for_labels_hits_and_offscreen_pickers() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"classify","task":{"kind":"decision","mode":"model","arms":[
            {"id":"zz_long_prefix_first","name":"First","description":"match 1","threshold":0.8},
            {"id":"zz_long_prefix_second","name":"Second","description":"match 2","threshold":0.7},
            {"id":"aa","name":"Third","description":"match 3","threshold":0.6}
        ]},"position":{"x":10,"y":-1}},
        {"id":"join","task":{"kind":"join","inputs":{}},"position":{"x":60,"y":15}}
    ],"edges":[]}));
    let v = View::new(Size {
        cols: 22,
        rows: 9,
        pixel_width: 0,
        pixel_height: 0,
    });
    e.focus(v);
    let (scene, _) = e.scene(screen());
    let card = scene.cards.last().unwrap();
    assert_eq!(card.h, 9);
    for slot in 0..3 {
        let (x, y) = card.ports[slot];
        assert_eq!(
            e.hit(screen(), (x + e.camera.x, y + e.camera.y)),
            Some(Hit::Output(0, slot))
        );
    }
    assert_eq!(e.hit(screen(), (19, 3)), Some(Hit::Output(0, 1)));
    assert_eq!(e.hit(screen(), (12, 1)), Some(Hit::Input(0, 0)));
    e.action(Action::Wire, v).unwrap();
    let Mode::Menu(m) = &e.mode else { panic!() };
    assert_eq!(m.items[0].1, "classify.zz_long_prefix_first");
    assert_eq!(m.items[2].1, "classify.aa");
    for point in [(3, 4), (3, 2)] {
        e.mouse(Mouse::Down, point, v).unwrap();
        e.mouse(Mouse::Up, point, v).unwrap();
    }
    assert_eq!(e.graph().edges[0].from, "classify.zz_long_prefix_second");
    assert_eq!(e.graph().edges[0].to, "join.classify");
    let (scene, _) = e.scene(screen());
    assert_eq!(scene.wires[0].points[0], scene.cards[0].ports[1]);
}

#[test]
fn feedback_requires_an_explicit_loop_input_and_an_exclusive_descendant() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"seed","task":{"kind":"json_input","value":{"ok":true}}},
        {"id":"header","task":{"kind":"loop","format":"json","max_iterations":2}},
        {"id":"test","task":{"kind":"decision","mode":"if","pointer":"/ok"}},
        {"id":"other","task":{"kind":"decision","mode":"if"}}
    ],"edges":[{"from":"seed.out","to":"header.seed"},{"from":"header.out","to":"test.in"}]}));
    let v = screen();
    let feedback = Hit::Input(1, 0);
    assert_eq!(e.port_label(feedback), "header.again");
    assert!(e.wire_hit(Hit::Output(2, 1), Hit::Card(1), v).is_err());
    assert!(e.wire_hit(feedback, Hit::Output(0, 0), v).is_err());
    assert!(e.wire_hit(feedback, Hit::Output(3, 0), v).is_err());
    assert!(e.wire_hit(feedback, Hit::Card(2), v).is_err());
    assert!(!e.dirty());
    e.targets(feedback).unwrap();
    let Mode::Menu(m) = &e.mode else { panic!() };
    assert_eq!(m.items.len(), 2);
    assert_eq!(m.items[1].1, "test.false");
    keys(&mut e, "\t\n");
    let edge = e.graph().edges.last().unwrap();
    assert_eq!(edge.from, "test.false");
    assert!(e.graph().feedback(edge));
    let (scene, _) = e.scene(screen());
    let wire = scene.wires.last().unwrap();
    let h = scene.cards.last().unwrap();
    assert_eq!(wire.points.last(), Some(&(h.x, h.y + 4)));
    // The generator cannot bypass the exit Decision. Its feedback arm
    // cannot also publish a result. Invariant upstream data remains usable.
    e.targets(Hit::Input(3, 0)).unwrap();
    let Mode::Menu(m) = &e.mode else { panic!() };
    assert_eq!(
        m.items.iter().map(|i| i.1.as_str()).collect::<Vec<_>>(),
        ["seed.out", "test.true"]
    );
    e.cancel(v);
    keys(&mut e, "z");
    assert!(!e.dirty());
}

#[test]
fn zoomed_ports_and_drags_use_the_same_projection_even_at_negative_positions() {
    let mut e = editor(json!({"version":1,"nodes":[
        {"id":"work","task":{"kind":"shell","command":"cat","inputs":{"a":"text","b":"text"}},
         "position":{"x":-25,"y":-7}}
    ],"edges":[]}));
    let view = screen();
    for zoom in [Zoom::Large, Zoom::Detail] {
        e.zoom = zoom;
        e.focus(view);
        let (scene, _) = e.scene(view);
        let card = &scene.cards[0];
        for (point, hit) in
            card.ports
                .iter()
                .zip([Hit::Output(0, 0), Hit::Input(0, 0), Hit::Input(0, 1)])
        {
            assert!(view.on_canvas((point.0, point.1 + view.y)));
            assert_eq!(
                e.hit(view, (point.0 + e.camera.x, point.1 + e.camera.y)),
                Some(hit)
            );
        }
        let down = (card.x + 4, card.y + view.y + 1);
        let moved = (down.0 + zoom.scale(5), down.1 + zoom.scale(5));
        e.mouse(Mouse::Down, down, view).unwrap();
        e.mouse(Mouse::Drag, moved, view).unwrap();
        e.mouse(Mouse::Up, moved, view).unwrap();
        assert_eq!(e.selected().unwrap().position, Some(pos(-20, -2)));
        e.action(Action::Undo, view).unwrap();
        assert!(!e.dirty());
    }
}

#[test]
fn projection_round_trips_without_pan_limits_truncating_the_extremes() {
    for zoom in [Zoom::Normal, Zoom::Large, Zoom::Detail] {
        for x in [-WORLD_LIMIT, -25, -1, 0, 4, 35, WORLD_LIMIT] {
            let p = pos(x, -x);
            let projected = zoom.project(p);
            assert_eq!(camera(projected.x, projected.y), projected);
            assert_eq!(zoom.unproject(projected.x, projected.y), p);
        }
    }
}
