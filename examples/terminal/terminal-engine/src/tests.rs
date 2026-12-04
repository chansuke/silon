use terminal_core::{MouseButton, MouseKind, Pixel};

use super::*;

fn engine(cols: u16, rows: u16) -> Engine {
    Engine::new(Size {
        cols,
        rows,
        cell: None,
    })
    .unwrap()
}

fn key(name: &str, text: Option<&str>) -> Key {
    Key {
        key: name.into(),
        text: text.map(Into::into),
        ..Key::default()
    }
}

#[test]
fn text_is_split_into_spans_by_style() {
    let mut e = engine(20, 3);
    e.feed(b"\x1b[31mred\x1b[0m plain\r\n\x1b[1;4mbold\x1b[0m");
    let screen = e.screen().unwrap();

    assert_eq!(screen.text(), ["red plain", "bold", ""]);
    let first = &screen.lines[0];
    assert_eq!(first[0].text, "red");
    assert!(first[0].fg.is_some());
    assert_eq!(first[1].text, " plain");
    assert_eq!(first[1].fg, None);
    assert!(screen.lines[1][0].bold && screen.lines[1][0].underline);
    assert_eq!(screen.cursor, Some((1, 4)));
}

#[test]
fn trailing_blanks_are_dropped_unless_they_have_a_background() {
    let mut e = engine(10, 2);
    e.feed(b"ab   \r\n\x1b[44mbar  \x1b[0m");
    let screen = e.screen().unwrap();

    assert_eq!(screen.lines[0].len(), 1);
    assert_eq!(screen.lines[0][0].text, "ab");
    assert_eq!(screen.lines[1][0].text, "bar  ");
    assert!(screen.lines[1][0].bg.is_some());
}

#[test]
fn inverse_swaps_the_colors() {
    let mut e = engine(10, 1);
    e.feed(b"\x1b[7mx");
    let span = &e.screen().unwrap().lines[0][0];

    assert!(span.fg.is_some() && span.bg.is_some());
    assert_ne!(span.fg, span.bg);
}

#[test]
fn wide_and_combined_characters_are_units_with_their_cells() {
    let mut e = engine(10, 1);
    e.feed("a日本e\u{301}x".as_bytes());
    let screen = e.screen().unwrap();

    let spans: Vec<(&str, Option<u8>)> = screen.lines[0]
        .iter()
        .map(|span| (span.text.as_str(), span.cells))
        .collect();
    assert_eq!(
        spans,
        [
            ("a", None),
            ("日", Some(2)),
            ("本", Some(2)),
            ("e\u{301}", Some(1)),
            ("x", None),
        ]
    );
    assert_eq!(screen.cursor, Some((0, 7)));
}

#[test]
fn a_wide_character_that_does_not_fit_starts_the_next_row() {
    let mut e = engine(4, 2);
    e.feed("abc日".as_bytes());
    let screen = e.screen().unwrap();

    assert_eq!(screen.text(), ["abc", "日"]);
    assert_eq!(screen.cursor, Some((1, 2)));
}

#[test]
fn a_hidden_cursor_is_not_shown() {
    let mut e = engine(10, 1);
    e.feed(b"\x1b[?25l");
    assert_eq!(e.screen().unwrap().cursor, None);
}

#[test]
fn queries_titles_directories_and_bells_are_reported() {
    let mut e = engine(10, 2);
    let reports = e.feed(b"\x1b[2;3H\x1b[6n\x1b]2;vim\x07\x1b]7;file://host/tmp\x07\x07");

    assert_eq!(
        reports,
        [
            Report::Reply(b"\x1b[2;3R".to_vec()),
            Report::Title("vim".into()),
            Report::Cwd("file://host/tmp".into()),
            Report::Bell,
        ]
    );
}

#[test]
fn resizing_changes_the_grid() {
    let mut e = engine(10, 2);
    e.resize(Size {
        cols: 4,
        rows: 5,
        cell: None,
    })
    .unwrap();

    assert_eq!(e.screen().unwrap().lines.len(), 5);
    let reports = e.feed(b"\x1b[18t");
    assert_eq!(reports, [Report::Reply(b"\x1b[8;5;4t".to_vec())]);
}

#[test]
fn keys_follow_the_modes_the_program_set() {
    let mut e = engine(10, 1);
    assert_eq!(e.key(&key("a", Some("a"))).unwrap(), b"a");
    assert_eq!(e.key(&key("enter", Some("\n"))).unwrap(), b"\r");
    assert_eq!(e.key(&key("up", None)).unwrap(), b"\x1b[A");

    let ctrl_c = Key {
        ctrl: true,
        ..key("c", None)
    };
    assert_eq!(e.key(&ctrl_c).unwrap(), [0x03]);
    let shift_a = Key {
        shift: true,
        ..key("a", Some("A"))
    };
    assert_eq!(e.key(&shift_a).unwrap(), b"A");

    // Application cursor keys, as vim and less ask for.
    e.feed(b"\x1b[?1h");
    assert_eq!(e.key(&key("up", None)).unwrap(), b"\x1bOA");
}

#[test]
fn keys_libghostty_does_not_name_type_their_text() {
    let mut e = engine(10, 1);
    assert_eq!(e.key(&key("é", Some("é"))).unwrap(), "é".as_bytes());
    let ctrl = Key {
        ctrl: true,
        ..key("é", Some("é"))
    };
    assert_eq!(e.key(&ctrl).unwrap(), b"");
    assert_eq!(e.key(&key("shift", None)).unwrap(), b"");
}

#[test]
fn pastes_are_bracketed_when_the_program_asks() {
    let mut e = engine(10, 1);
    assert_eq!(e.paste("ls\n").unwrap(), b"ls\r");

    e.feed(b"\x1b[?2004h");
    assert_eq!(e.paste("ls\n").unwrap(), b"\x1b[200~ls\n\x1b[201~");
}

#[test]
fn every_named_key_has_a_code() {
    let names = [
        "enter",
        "tab",
        "backspace",
        "escape",
        "space",
        "up",
        "down",
        "left",
        "right",
        "home",
        "end",
        "pageup",
        "pagedown",
        "insert",
        "delete",
        "f1",
        "f12",
        "a",
        "z",
        "0",
        "9",
        "`",
        "\\",
        "[",
        "]",
        ",",
        "=",
        "-",
        ".",
        "'",
        ";",
        "/",
        " ",
    ];
    for name in names {
        assert!(code(name).is_some(), "{name}");
    }
    for name in ["f0", "f13", "shift", "é", ""] {
        assert!(code(name).is_none(), "{name}");
    }
}

fn lines_of(e: &mut Engine, count: usize) {
    for i in 0..count {
        e.feed(format!("line {i}\r\n").as_bytes());
    }
}

#[test]
fn scrolling_up_shows_history_and_a_key_returns_to_the_bottom() {
    let mut e = engine(10, 3);
    lines_of(&mut e, 10);
    assert!(!e.screen().unwrap().scrolled_back);

    assert_eq!(e.scroll(-2).unwrap(), b"");
    let screen = e.screen().unwrap();
    assert!(screen.scrolled_back);
    assert_eq!(screen.text()[0], "line 6");

    e.scroll(1).unwrap();
    assert_eq!(e.screen().unwrap().text()[0], "line 7");

    e.key(&key("a", Some("a"))).unwrap();
    let screen = e.screen().unwrap();
    assert!(!screen.scrolled_back);
    // The last line ended with a newline, so the bottom row is empty; the
    // key itself only comes back if the program echoes it.
    assert_eq!(screen.text(), ["line 8", "line 9", ""]);
}

#[test]
fn pasting_returns_to_the_bottom() {
    let mut e = engine(10, 3);
    lines_of(&mut e, 10);
    e.scroll(-5).unwrap();

    e.paste("x").unwrap();

    assert!(!e.screen().unwrap().scrolled_back);
}

#[test]
fn full_screen_programs_get_arrow_keys_for_scrolling() {
    let mut e = engine(10, 3);
    e.feed(b"\x1b[?1049h");

    assert_eq!(e.scroll(-2).unwrap(), b"\x1b[A\x1b[A");
    assert_eq!(e.scroll(1).unwrap(), b"\x1b[B");

    // In application cursor mode, as less and vim set it.
    e.feed(b"\x1b[?1h");
    assert_eq!(e.scroll(-1).unwrap(), b"\x1bOA");
    assert!(!e.screen().unwrap().scrolled_back);
}

#[test]
fn typed_text_goes_as_it_is_and_returns_to_the_bottom() {
    let mut e = engine(10, 3);
    lines_of(&mut e, 10);
    e.scroll(-3).unwrap();

    assert_eq!(e.text("日本語\n"), "日本語\n".as_bytes());
    assert!(!e.screen().unwrap().scrolled_back);
}

fn at(row: u16, col: u16) -> Point {
    Point { row, col }
}

fn select(e: &mut Engine, from: Point, to: Point) {
    e.select_from(from).unwrap();
    e.select_to(to).unwrap();
}

#[test]
fn a_selection_stays_on_its_text_when_output_scrolls_it() {
    let mut e = engine(10, 3);
    e.feed(b"one\r\ntwo\r\nthree");
    select(&mut e, at(1, 0), at(2, 2));
    assert_eq!(e.screen().unwrap().selection, Some((at(1, 0), at(2, 2))));

    e.feed(b"\r\nfour");
    assert_eq!(e.screen().unwrap().selection, Some((at(0, 0), at(1, 2))));

    e.feed(b"\r\nfive");
    let screen = e.screen().unwrap();
    assert_eq!(screen.text(), ["three", "four", "five"]);
    assert_eq!(screen.selection, Some((at(0, 0), at(0, 2))));

    e.feed(b"\r\nsix");
    assert_eq!(e.screen().unwrap().selection, None);
    assert_eq!(e.selected_text().unwrap().as_deref(), Some("two\nth"));

    e.scroll(-1).unwrap();
    assert_eq!(e.screen().unwrap().selection, Some((at(0, 0), at(0, 2))));
}

#[test]
fn a_drag_can_go_on_after_scrolling_and_end_before_it_started() {
    let mut e = engine(10, 3);
    lines_of(&mut e, 6);
    e.select_from(at(0, 4)).unwrap();
    e.scroll(-2).unwrap();
    e.select_to(at(1, 5)).unwrap();

    // The press was on "line 4", now below "line 2" to "line 4".
    assert_eq!(e.screen().unwrap().selection, Some((at(1, 5), at(2, 4))));
    assert_eq!(e.selected_text().unwrap().as_deref(), Some("3\nline"));

    e.scroll(-2).unwrap();
    assert_eq!(e.screen().unwrap().selection, None, "it is below the view");
    e.scroll(1).unwrap();
    let below = e.screen().unwrap().selection;
    assert_eq!(below, Some((at(2, 5), at(2, 10))), "cut at the last row");
}

#[test]
fn a_selection_takes_wide_characters_whole() {
    let mut e = engine(10, 2);
    e.feed("a日本語b".as_bytes());
    select(&mut e, at(0, 1), at(0, 5));
    assert_eq!(e.screen().unwrap().selection, Some((at(0, 1), at(0, 5))));
    assert_eq!(e.selected_text().unwrap().as_deref(), Some("日本"));

    // From the middle of one to the middle of another, backwards.
    select(&mut e, at(0, 6), at(0, 2));
    assert_eq!(e.screen().unwrap().selection, Some((at(0, 1), at(0, 5))));
    assert_eq!(e.selected_text().unwrap().as_deref(), Some("日本"));
}

#[test]
fn copied_text_joins_wrapped_lines_and_drops_trailing_blanks() {
    let mut e = engine(4, 4);
    e.feed(b"abcdef\r\ng");
    select(&mut e, at(0, 1), at(9, 9));

    assert_eq!(e.selected_text().unwrap().as_deref(), Some("bcdef\ng"));
}

#[test]
fn a_selection_keeps_its_text_when_the_lines_rewrap() {
    let mut e = engine(10, 4);
    e.feed(b"abcdefgh\r\nnext");
    select(&mut e, at(0, 2), at(0, 7));

    e.resize(Size {
        cols: 4,
        rows: 4,
        cell: None,
    })
    .unwrap();

    assert_eq!(e.selected_text().unwrap().as_deref(), Some("cdefg"));
    assert_eq!(e.screen().unwrap().selection, Some((at(0, 2), at(1, 3))));
}

#[test]
fn a_selection_reaches_the_last_column() {
    let mut e = engine(4, 2);
    e.feed(b"abcd");
    select(&mut e, at(0, 4), at(0, 2));

    assert_eq!(e.screen().unwrap().selection, Some((at(0, 2), at(0, 4))));
    assert_eq!(e.selected_text().unwrap().as_deref(), Some("cd"));

    // The end of one row and the start of the next enclose no cell.
    select(&mut e, at(0, 4), at(1, 0));
    assert_eq!(e.selected_text().unwrap(), None);
}

#[test]
fn a_click_selects_nothing_and_a_drag_needs_a_press() {
    let mut e = engine(10, 1);
    e.feed(b"ab");
    e.select_to(at(0, 2)).unwrap();
    assert_eq!(e.screen().unwrap().selection, None);

    select(&mut e, at(0, 0), at(0, 2));
    e.select_from(at(0, 1)).unwrap();
    assert_eq!(e.screen().unwrap().selection, None);
    assert_eq!(e.selected_text().unwrap(), None);
}

#[test]
fn typing_drops_the_selection() {
    let mut e = engine(10, 1);
    e.feed(b"ab");
    let drops: [fn(&mut Engine); 3] = [
        |e| drop(e.key(&key("a", Some("a"))).unwrap()),
        |e| drop(e.text("x")),
        |e| drop(e.paste("y").unwrap()),
    ];
    for drop_it in drops {
        select(&mut e, at(0, 0), at(0, 2));
        assert!(e.screen().unwrap().selection.is_some());
        drop_it(&mut e);
        assert_eq!(e.screen().unwrap().selection, None);
    }
}

#[test]
fn a_selection_belongs_to_the_screen_it_was_made_on() {
    let mut e = engine(10, 2);
    e.feed(b"shell");
    select(&mut e, at(0, 0), at(0, 5));

    e.feed(b"\x1b[?1049h\x1b[Heditor");
    assert_eq!(e.screen().unwrap().selection, None);
    assert_eq!(e.selected_text().unwrap(), None);

    e.select_to(at(0, 2)).unwrap();
    assert_eq!(e.screen().unwrap().selection, None);
}

fn mouse(kind: MouseKind, row: u16, col: u16) -> Mouse {
    Mouse {
        kind,
        cell: at(row, col),
        edge: at(row, col),
        pixel: Pixel::default(),
        shift: false,
        alt: false,
        ctrl: false,
    }
}

const LEFT: MouseButton = MouseButton::Left;

/// Feeds each event to the engine and returns all it sends the program.
fn sent(e: &mut Engine, events: &[Mouse]) -> String {
    let bytes = events.iter().flat_map(|event| e.mouse(event).unwrap());
    String::from_utf8(bytes.collect()).unwrap()
}

#[test]
fn the_mouse_selects_and_scrolls_when_the_program_does_not_track_it() {
    let mut e = engine(10, 3);
    lines_of(&mut e, 10);
    let events = [
        mouse(MouseKind::Wheel(-2), 0, 0),
        mouse(MouseKind::Press(LEFT), 0, 0),
        mouse(MouseKind::Move(Some(LEFT)), 0, 4),
        mouse(MouseKind::Release(LEFT), 0, 4),
        mouse(MouseKind::Press(MouseButton::Right), 1, 1),
        mouse(MouseKind::Move(Some(MouseButton::Right)), 1, 2),
        mouse(MouseKind::Move(None), 2, 2),
    ];

    assert_eq!(sent(&mut e, &events), "");
    let screen = e.screen().unwrap();
    assert!(screen.scrolled_back);
    assert_eq!(screen.selection, Some((at(0, 0), at(0, 4))));
}

#[test]
fn a_program_that_tracks_the_mouse_gets_its_buttons_drags_and_wheel() {
    let mut e = engine(20, 5);
    e.feed("日本x\x1b[?1002h\x1b[?1006h".as_bytes());
    let events = [
        mouse(MouseKind::Press(LEFT), 0, 4),
        mouse(MouseKind::Move(Some(LEFT)), 1, 3),
        mouse(MouseKind::Release(LEFT), 1, 3),
        mouse(MouseKind::Move(None), 2, 2),
        Mouse {
            ctrl: true,
            alt: true,
            ..mouse(MouseKind::Press(MouseButton::Right), 4, 19)
        },
        mouse(MouseKind::Release(MouseButton::Right), 4, 19),
        mouse(MouseKind::Press(MouseButton::Middle), 0, 0),
        mouse(MouseKind::Release(MouseButton::Middle), 0, 0),
        mouse(MouseKind::Wheel(-2), 2, 1),
        mouse(MouseKind::Wheel(1), 2, 1),
    ];

    assert_eq!(
        sent(&mut e, &events).replace('\x1b', ""),
        "[<0;5;1M[<32;4;2M[<0;4;2m[<26;20;5M[<2;20;5m[<1;1;1M[<1;1;1m\
         [<64;2;3M[<64;2;3M[<65;2;3M"
    );
    assert_eq!(e.screen().unwrap().selection, None);
}

#[test]
fn a_program_that_asks_for_pixels_gets_them_and_the_cell_size() {
    let cell = CellPixels {
        width: 10,
        height: 20,
    };
    let mut e = Engine::new(Size {
        cols: 20,
        rows: 5,
        cell: Some(cell),
    })
    .unwrap();
    assert_eq!(
        engine(20, 5).feed(b"\x1b[14t\x1b[16t"),
        [
            Report::Reply(b"\x1b[4;0;0t".to_vec()),
            Report::Reply(b"\x1b[6;0;0t".to_vec()),
        ]
    );
    let replies = e.feed(b"\x1b[14t\x1b[16t");
    assert_eq!(
        replies,
        [
            Report::Reply(b"\x1b[4;100;200t".to_vec()),
            Report::Reply(b"\x1b[6;20;10t".to_vec()),
        ]
    );

    e.feed(b"\x1b[?1000h\x1b[?1016h");
    let pressed = Mouse {
        pixel: Pixel { x: 47, y: 33 },
        ..mouse(MouseKind::Press(LEFT), 1, 4)
    };
    // An event that gives only its cell, as an agent may send, reports
    // the middle of that cell. Pixels count from 1, as cells do.
    let only_cell = mouse(MouseKind::Release(LEFT), 1, 4);
    // So does a pixel past the cell.
    let past_cell = Mouse {
        pixel: Pixel { x: 55, y: 33 },
        ..mouse(MouseKind::Press(LEFT), 1, 4)
    };
    assert_eq!(
        sent(&mut e, &[pressed, only_cell, past_cell]).replace('\x1b', ""),
        "[<0;48;34M[<0;46;31m[<0;46;34M"
    );

    // Cells are still reported as cells.
    e.feed(b"\x1b[?1006h");
    assert_eq!(sent(&mut e, &[pressed]), "\x1b[<0;5;2M");
}

#[test]
fn moves_without_a_button_go_only_to_programs_that_ask_for_them() {
    let mut e = engine(10, 2);
    e.feed(b"\x1b[?1002h\x1b[?1006h");
    assert!(!e.screen().unwrap().hover);

    e.feed(b"\x1b[?1003h");
    assert!(e.screen().unwrap().hover);
    let moved = [mouse(MouseKind::Move(None), 1, 2)];
    assert_eq!(sent(&mut e, &moved), "\x1b[<35;3;2M");
}

#[test]
fn shift_selects_even_when_the_program_tracks_the_mouse() {
    let mut e = engine(10, 2);
    e.feed(b"text\x1b[?1003h\x1b[?1006h");
    let shifted = |kind, col| Mouse {
        shift: true,
        ..mouse(kind, 0, col)
    };
    let events = [
        shifted(MouseKind::Press(LEFT), 0),
        // Letting go of Shift does not hand the drag to the program.
        mouse(MouseKind::Move(Some(LEFT)), 0, 3),
        mouse(MouseKind::Release(LEFT), 0, 3),
        shifted(MouseKind::Move(None), 1),
    ];
    assert_eq!(sent(&mut e, &events), "");
    assert_eq!(e.screen().unwrap().selection, Some((at(0, 0), at(0, 3))));

    // A press the program gets drops the selection, and its release
    // reaches the program even with Shift held by then.
    let events = [
        mouse(MouseKind::Press(LEFT), 0, 1),
        shifted(MouseKind::Release(LEFT), 1),
    ];
    assert_eq!(
        sent(&mut e, &events).replace('\x1b', ""),
        "[<0;2;1M[<4;2;1m"
    );
    assert_eq!(e.screen().unwrap().selection, None);
}

#[test]
fn mouse_places_follow_a_resize() {
    let mut e = engine(4, 2);
    e.feed(b"\x1b[?1000h\x1b[?1006h");
    e.resize(Size {
        cols: 30,
        rows: 9,
        cell: None,
    })
    .unwrap();

    let press = [mouse(MouseKind::Press(LEFT), 8, 29)];
    assert_eq!(sent(&mut e, &press), "\x1b[<0;30;9M");
}

#[test]
fn every_digit_and_letter_has_its_own_code() {
    use key::Key as K;
    let digits = [
        K::Digit0,
        K::Digit1,
        K::Digit2,
        K::Digit3,
        K::Digit4,
        K::Digit5,
        K::Digit6,
        K::Digit7,
        K::Digit8,
        K::Digit9,
    ];
    for (n, digit) in digits.into_iter().enumerate() {
        assert_eq!(code(&n.to_string()), Some(digit));
    }
    assert_eq!(code("b"), Some(K::B));
    assert_eq!(code("Y"), Some(K::Y));
}

/// An engine whose program asked for the kitty keyboard protocol, where
/// keys with modifiers are sent as code points.
fn kitty() -> Engine {
    let mut e = engine(10, 1);
    e.feed(b"\x1b[>1u");
    e
}

fn ctrl(name: &str) -> Key {
    Key {
        ctrl: true,
        ..key(name, None)
    }
}

#[test]
fn kitty_keys_are_named_by_their_own_code_point() {
    let mut e = kitty();
    assert_eq!(e.key(&ctrl("a")).unwrap(), b"\x1b[97;5u");
    assert_eq!(e.key(&ctrl(";")).unwrap(), b"\x1b[59;5u");
    // Not by the one of the key before it.
    assert_eq!(e.key(&ctrl("space")).unwrap(), b"\x1b[32;5u");
    assert_eq!(kitty().key(&ctrl("space")).unwrap(), b"\x1b[32;5u");
}

#[test]
fn only_keys_that_type_a_character_have_a_code_point() {
    assert_eq!(code_point("a"), 'a');
    assert_eq!(code_point("é"), 'é');
    assert_eq!(code_point("space"), ' ');
    assert_eq!(code_point("enter"), '\0');
    assert_eq!(code_point(""), '\0');
}

#[test]
fn shift_is_used_up_only_by_the_text_it_changes() {
    let shift = |name: &str, text: Option<&str>| Key {
        shift: true,
        ..key(name, text)
    };
    let mut e = kitty();
    assert_eq!(e.key(&shift("a", Some("A"))).unwrap(), b"A");
    assert_eq!(e.key(&shift("enter", Some("\n"))).unwrap(), b"\x1b[13;2u");
    assert_eq!(e.key(&shift("up", None)).unwrap(), b"\x1b[1;2A");
    assert_eq!(e.key(&key("a", Some("a"))).unwrap(), b"a");
}

#[test]
fn each_held_button_is_released_to_the_program() {
    let mut e = engine(10, 2);
    e.feed(b"\x1b[?1002h\x1b[?1006h");
    let right = MouseButton::Right;
    let events = [
        mouse(MouseKind::Press(LEFT), 0, 0),
        mouse(MouseKind::Press(right), 0, 1),
        mouse(MouseKind::Release(LEFT), 0, 2),
        // Released already, so it is not the program's any more.
        mouse(MouseKind::Release(LEFT), 0, 3),
        mouse(MouseKind::Release(right), 0, 4),
    ];
    assert_eq!(
        sent(&mut e, &events).replace('\x1b', ""),
        "[<0;1;1M[<2;2;1M[<0;3;1m[<2;5;1m"
    );
}

#[test]
fn the_mouse_outside_the_screen_is_at_its_nearest_cell() {
    let mut e = engine(10, 3);
    e.feed(b"\x1b[?1002h\x1b[?1006h");
    let events = [
        mouse(MouseKind::Press(LEFT), 3, 10),
        mouse(MouseKind::Move(Some(LEFT)), 99, 4),
        mouse(MouseKind::Move(Some(LEFT)), 1, 99),
        mouse(MouseKind::Release(LEFT), 1, 99),
    ];
    assert_eq!(
        sent(&mut e, &events).replace('\x1b', ""),
        "[<0;10;3M[<32;5;3M[<32;10;2M[<0;10;2m"
    );
}

#[test]
fn a_selection_that_ends_where_the_screen_starts_is_not_visible() {
    let mut e = engine(10, 2);
    e.feed(b"one\r\ntwo");
    select(&mut e, at(0, 0), at(1, 0));
    assert_eq!(e.screen().unwrap().selection, Some((at(0, 0), at(1, 0))));

    e.feed(b"\r\nthree");
    assert_eq!(e.screen().unwrap().text(), ["two", "three"]);
    assert_eq!(e.screen().unwrap().selection, None);
}
