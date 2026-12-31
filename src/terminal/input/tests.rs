use super::*;

#[test]
fn input_survives_all_chunk_boundaries_during_discovery() {
    let wire = format!(
        "🛠\x1b_Gi=3;OK\x1b\\\x1b_Gi={QUERY_ID};OK\x1b\\\x1b[?1;2c\x1b[1;5D\x1bOH\t\x13\r\x7f\x1b[Z"
    );
    for chunk_size in 1..=wire.len() {
        let mut input = Input::default();
        for chunk in wire.as_bytes().chunks(chunk_size) {
            input.feed(chunk);
        }
        assert_eq!(input.graphics, Some(true));
        assert_eq!(
            input.events,
            [
                Key::Char('🛠'),
                Key::Left,
                Key::Home,
                Key::Tab,
                Key::Ctrl('s'),
                Key::Enter,
                Key::Backspace,
                Key::BackTab
            ]
            .map(Event::Key)
        );
    }
}

#[test]
fn da_or_error_selects_text_and_late_replies_are_inert() {
    let mut input = Input::default();
    input.feed(format!("\x1b[?1;2c\x1b_Gi={QUERY_ID};OK\x1b\\").as_bytes());
    assert_eq!(input.graphics, Some(false));
    input.graphics = Some(true);
    input.feed(b"\x1b_Gi=9;ENOENT:gone\x1b\\");
    assert_eq!(input.graphics, Some(true));
    let id = crate::pixels::image_id();
    input.feed(format!("\x1b_Gp=1,i={id};EINVAL:bad\x1b\\\x1b_Gi={QUERY_ID};OK\x1b\\").as_bytes());
    assert_eq!(input.graphics, Some(false));
    assert!(input.events.is_empty());
}

#[test]
fn sgr_events_are_zero_based_and_ignore_unsupported_buttons_and_bad_coordinates() {
    let mut input = Input::default();
    for b in b"\x1b[<0;1;1M\x1b[<48;32;12M\x1b[<0;32;12m\x1b[<64;2;3M\x1b[<65;2;3M\x1b[<1;5;7M\x1b[<0;0;3M\x1b[<0;65536;7M" {
        input.feed(&[*b]);
    }
    assert_eq!(
        input.events,
        [
            Event::Mouse(Mouse::Down, 0, 0),
            Event::Mouse(Mouse::Drag, 31, 11),
            Event::Mouse(Mouse::Up, 31, 11),
            Event::Mouse(Mouse::ScrollUp, 1, 2),
            Event::Mouse(Mouse::ScrollDown, 1, 2)
        ]
    );
}

#[test]
fn even_oversized_paste_never_dispatches_shortcuts_or_replies() {
    let mut input = Input::default();
    let paste = format!("ø\n\x03q\x1b_Gi={QUERY_ID};OK\x1b\\\x1b[20\x1b");
    for b in format!("\x1b[200~{paste}\x1b[201~").bytes() {
        input.feed(&[b]);
    }
    input.feed(b"\x1b[200~");
    input.feed(&vec![b'a'; MAX_PASTE + 1]);
    input.feed(b"\x03q\x1b[201~x");
    assert_eq!(input.graphics, None);
    assert_eq!(
        input.events,
        [
            Event::Paste(paste),
            Event::PasteTooLarge,
            Event::Key(Key::Char('x'))
        ]
    );
}

#[test]
fn the_paste_limit_is_in_bytes_and_the_rejection_is_one_event() {
    let mut input = Input::default();
    for n in [MAX_PASTE, MAX_PASTE + 1, MAX_PASTE + 999] {
        input.feed(b"\x1b[200~");
        input.feed(&vec![b't'; n]);
        input.feed(b"\x1b[20");
        assert!(input.events.is_empty());
        input.feed(b"1~");
        assert_eq!(input.events.len(), 1);
        let event = input.events.pop_front().unwrap();
        if n == MAX_PASTE {
            assert!(matches!(event, Event::Paste(t) if t.len() == MAX_PASTE));
        } else {
            assert_eq!(event, Event::PasteTooLarge);
        }
    }
}

#[test]
fn recover_from_bad_utf8_and_interrupted_control_sequences() {
    let mut input = Input::default();
    input.feed(b"\xe0s\x1b_Gi=1;ERROR\x1b[?1;2c\x1b[1;\x03");
    assert_eq!(input.graphics, Some(false));
    assert_eq!(
        input.events,
        [Event::Key(Key::Char('s')), Event::Key(Key::Ctrl('c'))]
    );
}

#[test]
fn an_old_escape_still_accepts_queued_bytes_until_input_goes_idle() {
    let mut input = Input::default();
    input.feed(b"\x1b");
    input.idle();
    assert!(input.events.is_empty());
    input.mode = Mode::Escape(Instant::now() - ESC_DELAY);
    assert!(input.escape_delay().is_zero());
    input.feed(b"[6~");
    input.mode = Mode::Escape(Instant::now() - ESC_DELAY);
    input.idle();
    input.idle();
    assert_eq!(
        input.events,
        [Event::Key(Key::PageDown), Event::Key(Key::Esc)]
    );
}

#[test]
fn horizontal_and_shift_wheels_leave_ordinary_drag_modifiers_alone() {
    let mut input = Input::default();
    input.feed(b"\x1b[<66;1;1M\x1b[<67;1;1M\x1b[<68;1;1M\x1b[<69;1;1M\x1b[<36;1;1M");
    assert_eq!(
        input.events,
        [
            Mouse::ScrollLeft,
            Mouse::ScrollRight,
            Mouse::ScrollLeft,
            Mouse::ScrollRight,
            Mouse::Drag
        ]
        .map(|m| Event::Mouse(m, 0, 0))
    );
}
