//! Tests of shell failure detection, the plain window UI/tabs/dropdown, escape hatch and
//! host-reserved chords (#333, ADR 0064).

use achart_abi::commands::{Command as AppCommand, MenuContext};
use achart_abi::manifest::{Role, StaticManifest};
use achart_abi::panel::{Cursor, Event, Handled};
use achart_abi::shell::{KeyboardTarget, ShellResponse, ShellViewed};
use achart_core::WindowId;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TextEvent, TouchPhase, WheelDelta, WheelEvent,
};
use achart_draw::theme::{Layer, LengthToken, Token, Value};
use achart_draw::{Command, Point};
use achart_host::{Chord, ChordKey, Commands, PluginError, ShellFailure, with_section};
use winit::dpi::LogicalSize;

use super::swap::{SHELL_B, load_shell_b};
use super::{
    App, SHELL, SIZE, clip, key_press, labels, moved, press, rect, release, secondary, texts, touch,
};
use crate::host::HUNG_VIEW_TICKS;
use crate::host::tests::{form_settings, wasm};
use crate::{
    KeyOverrides, Keymap, PrimaryModifier, ReservedAction, ReservedChords, ShellChoice,
    ShellContext, ShellEffect, default_shell_chord,
};

/// Encodes a raw minimal WASM module that exports `memory`, `alloc`, `free` and `call`,
/// returning `answers[0]`, then `answers[1]`, etc. (sticking on the last answer).
fn scripted_shell_wasm(manifest_bytes: &[u8], answers: &[&[u8]]) -> Vec<u8> {
    assert!(!answers.is_empty() && answers.len() <= 8);
    let mut offsets = Vec::new();
    let mut data_bytes = Vec::new();
    let mut cursor: u32 = 0x100;
    for answer in answers {
        let len = u32::try_from(answer.len()).unwrap();
        offsets.push((cursor, len));
        data_bytes.extend_from_slice(answer);
        cursor += len;
    }

    let mut wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    let type_sec = [
        3, 0x60, 1, 0x7f, 1, 0x7f, 0x60, 2, 0x7f, 0x7f, 0, 0x60, 2, 0x7f, 0x7f, 1, 0x7e,
    ];
    push_section(&mut wasm, 1, &type_sec);
    push_section(&mut wasm, 3, &[3, 0, 1, 2]);
    push_section(&mut wasm, 5, &[1, 0x00, 1]);
    push_section(&mut wasm, 6, &[1, 0x7f, 1, 0x41, 0, 0x0b]);

    let mut export_sec = vec![4];
    push_export(&mut export_sec, "memory", 2, 0);
    push_export(&mut export_sec, "alloc", 0, 0);
    push_export(&mut export_sec, "free", 0, 1);
    push_export(&mut export_sec, "call", 0, 2);
    push_section(&mut wasm, 7, &export_sec);

    let mut f0 = vec![0, 0x41];
    push_sleb(&mut f0, 0x1000);
    f0.push(0x0b);
    let f1 = [0, 0x0b];
    let f2 = encode_scripted_call(&offsets);

    let mut code_sec = vec![3];
    push_vec(&mut code_sec, &f0);
    push_vec(&mut code_sec, &f1);
    push_vec(&mut code_sec, &f2);
    push_section(&mut wasm, 10, &code_sec);

    let mut data_sec = vec![1, 0, 0x41];
    push_sleb(&mut data_sec, 0x100);
    data_sec.push(0x0b);
    push_vec(&mut data_sec, &data_bytes);
    push_section(&mut wasm, 11, &data_sec);

    with_section(&wasm, achart_abi::manifest::SECTION, manifest_bytes).unwrap()
}

fn encode_scripted_call(offsets: &[(u32, u32)]) -> Vec<u8> {
    let mut f2 = vec![1, 1, 0x7f, 0x23, 0, 0x22, 2, 0x41, 1, 0x6a, 0x24, 0];
    for (idx, &(ptr, len)) in offsets.iter().enumerate() {
        let packed = (i64::from(ptr) << 32) | i64::from(len);
        if idx + 1 < offsets.len() {
            f2.extend_from_slice(&[0x20, 2, 0x41]);
            push_sleb(&mut f2, i64::try_from(idx).unwrap());
            f2.extend_from_slice(&[0x46, 0x04, 0x40, 0x42]);
            push_sleb(&mut f2, packed);
            f2.extend_from_slice(&[0x0f, 0x0b]);
        } else {
            f2.push(0x42);
            push_sleb(&mut f2, packed);
            f2.push(0x0f);
        }
    }
    f2.push(0x0b);
    f2
}

fn push_section(wasm: &mut Vec<u8>, id: u8, body: &[u8]) {
    wasm.push(id);
    push_vec(wasm, body);
}

fn push_vec(out: &mut Vec<u8>, bytes: &[u8]) {
    push_uleb(out, u64::try_from(bytes.len()).unwrap());
    out.extend_from_slice(bytes);
}

fn push_export(out: &mut Vec<u8>, name: &str, kind: u8, index: u32) {
    push_vec(out, name.as_bytes());
    out.push(kind);
    push_uleb(out, u64::from(index));
}

fn push_uleb(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn push_sleb(out: &mut Vec<u8>, mut value: i64) {
    loop {
        let byte = u8::try_from(value & 0x7f).unwrap();
        value >>= 7;
        let done = (value == 0 && (byte & 0x40) == 0) || (value == -1 && (byte & 0x40) != 0);
        out.push(if done { byte } else { byte | 0x80 });
        if done {
            break;
        }
    }
}

fn key_with(named: NamedKey, modifiers: Modifiers, state: KeyState) -> Input {
    Input::Key(KeyEvent {
        key: Key::Named(named),
        unmodified: Key::Named(named),
        state,
        modifiers,
    })
}

fn char_with(ch: &str, modifiers: Modifiers, state: KeyState) -> Input {
    Input::Key(KeyEvent {
        key: Key::Character(ch.into()),
        unmodified: Key::Character(ch.into()),
        state,
        modifiers,
    })
}

fn ctrl_shift_f12(state: KeyState) -> Input {
    key_with(
        NamedKey::F12,
        Modifiers {
            shift: true,
            control: true,
            ..Modifiers::NONE
        },
        state,
    )
}

fn plain_active(app: &App, key: crate::WindowKey) -> bool {
    app.windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .is_active()
}

fn popover_label(commands: &[Command], content: &str) -> Point {
    // Popover is drawn last, so search from the end.
    labels(commands)
        .into_iter()
        .rev()
        .find_map(|(text, origin)| (text == content).then_some(origin))
        .unwrap_or_else(|| panic!("no {content:?} in {:?}", texts(commands)))
}

#[test]
fn start_and_theme_errors_switch_every_window_to_plain_window() {
    const BAD_THEME_MANIFEST: StaticManifest = StaticManifest {
        id: "test.bad_theme",
        version: "0.1.0",
        roles: &[Role::Shell],
        permissions: &[],
        ..StaticManifest::BLANK
    };

    // 1. Start error turns every window into the plain window.
    let mut app = App::new("plain-fail-start", false);
    let (w1, _) = app.chart_window();
    let (w2, _) = app.chart_window();
    let theme = app.theme.clone();
    app.host
        .start_shell(SHELL, Some(vec![0; 3]), &theme, None)
        .unwrap();
    assert!(matches!(
        app.host.shell_failure(),
        Some(ShellFailure::Refused(_))
    ));
    for key in [w1, w2] {
        let all = texts(&app.draw(key));
        assert!(all.contains(&format!("{SHELL} stopped")), "{all:?}");
        assert!(all.contains(&"Restart".to_owned()), "{all:?}");
        assert!(all.contains(&"Reset layout".to_owned()), "{all:?}");
    }

    // 2. Theme error (raw WASM returning Done to Start, Error to Theme).
    let manifest = BAD_THEME_MANIFEST
        .encode::<{ BAD_THEME_MANIFEST.encoded_len() }>()
        .unwrap();
    let done = ShellResponse::Done.encode().unwrap();
    let err = ShellResponse::Error("theme rejected".into())
        .encode()
        .unwrap();
    let bad_wasm = scripted_shell_wasm(&manifest, &[&done, &err]);
    let mut app = App::new("plain-fail-theme", false);
    app.host.load_plugin(&bad_wasm, &[]).unwrap();
    let (key, _) = app.chart_window();
    let theme = app.theme.clone();
    app.host
        .start_shell("test.bad_theme", None, &theme, None)
        .unwrap();
    assert!(matches!(
        app.host.shell_failure(),
        Some(ShellFailure::Refused(_))
    ));
    let all = texts(&app.draw(key));
    assert!(
        all.contains(&"test.bad_theme stopped".to_owned()),
        "{all:?}"
    );
}

#[test]
fn installed_view_and_decode_errors_switch_windows_to_plain_window() {
    const BAD_DECODE_MANIFEST: StaticManifest = StaticManifest {
        id: "test.bad_decode",
        version: "0.1.0",
        roles: &[Role::Shell],
        permissions: &[],
        ..StaticManifest::BLANK
    };

    // 1. Installed error (`refuse-shell`).
    let mut app = App::new("plain-fail-installed", true);
    let (key, _) = app.chart_window();
    let commands = Commands {
        commands: vec![AppCommand::new("refuse-shell", "Refuse")],
        keybindings: Vec::new(),
        menu: Vec::new(),
    };
    app.host.shell_installed(&commands, &Keymap::default(), &[]);
    assert!(matches!(
        app.host.shell_failure(),
        Some(ShellFailure::Refused(_))
    ));
    assert!(texts(&app.draw(key)).contains(&format!("{SHELL} stopped")));

    // 2. View error (`break`) turns every window plain.
    let mut app = App::new("plain-fail-view", true);
    let (w1, _) = app.chart_window();
    let (w2, _) = app.chart_window();
    app.draw(w1);
    app.draw(w2);
    assert!(app.host.shell_command(WindowId(w1.0), "break"));
    let all1 = texts(&app.draw(w1));
    assert!(matches!(
        app.host.shell_failure(),
        Some(ShellFailure::Refused(_))
    ));
    assert!(all1.contains(&format!("{SHELL} stopped")), "{all1:?}");
    assert!(texts(&app.draw(w2)).contains(&format!("{SHELL} stopped")));

    // 3. Undecodable answer in View (raw WASM returning `[0xff, 0xff]`).
    let manifest = BAD_DECODE_MANIFEST
        .encode::<{ BAD_DECODE_MANIFEST.encoded_len() }>()
        .unwrap();
    let done = ShellResponse::Done.encode().unwrap();
    let bad_wasm = scripted_shell_wasm(&manifest, &[&done, &done, &[0xff_u8, 0xff_u8]]);
    let mut app = App::new("plain-fail-decode", false);
    app.host.load_plugin(&bad_wasm, &[]).unwrap();
    let (key, _) = app.chart_window();
    let theme = app.theme.clone();
    app.host
        .start_shell("test.bad_decode", None, &theme, None)
        .unwrap();
    assert_eq!(app.host.shell_failure(), None);
    let all = texts(&app.draw(key));
    assert!(matches!(
        app.host.shell_failure(),
        Some(ShellFailure::Answer(_))
    ));
    assert!(
        all.contains(&"test.bad_decode stopped".to_owned()),
        "{all:?}"
    );
}

#[test]
fn trap_fuel_and_deadline_fail_shell_while_input_and_command_errors_do_not() {
    // 1. Trap mid-Input (`trap-after-open`) keeps committed calls and turns plain.
    let mut app = App::new("plain-fail-trap", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "trap-after-open")
    );
    let tab = app.label(key, "All");
    let _ = app.input(key, &press(tab.x, tab.y));
    assert!(matches!(
        app.host.shell_failure(),
        Some(ShellFailure::Trapped(_))
    ));
    assert_eq!(app.windows.keys().len(), 2, "OpenWindow before trap stays");
    assert!(texts(&app.draw(key)).contains(&format!("{SHELL} stopped")));

    // 2. Fuel exhaustion in View (`burn-fuel`).
    let mut app = App::new("plain-fail-fuel", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    assert!(app.host.shell_command(WindowId(key.0), "burn-fuel"));
    assert!(texts(&app.draw(key)).contains(&format!("{SHELL} stopped")));
    assert_eq!(
        app.host.shell_failure(),
        Some(&ShellFailure::Trapped(PluginError::OutOfFuel))
    );

    // 3. View deadline exceeded (`spin` + `tick_during_views`).
    let mut app = App::new("plain-fail-deadline", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    assert!(app.host.shell_command(WindowId(key.0), "spin"));
    app.host.tick_during_views(HUNG_VIEW_TICKS);
    assert!(texts(&app.draw(key)).contains(&format!("{SHELL} stopped")));
    assert_eq!(
        app.host.shell_failure(),
        Some(&ShellFailure::Trapped(PluginError::DeadlineExceeded))
    );

    // 4. Error answers to Input and Command do NOT fail the shell.
    let mut app = App::new("plain-non-fatal", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    assert!(!app.windows.shell_command(&mut app.host, key, "nothing"));
    assert!(
        app.windows
            .shell_command(&mut app.host, key, "act-then-err")
    );
    assert!(app.windows.shell_command(&mut app.host, key, "fail-input"));
    let tab = app.label(key, "All");
    let _ = app.input(key, &press(tab.x, tab.y));
    assert_eq!(app.host.shell_failure(), None);
    assert!(app.shows(key, "All"));
}

#[test]
fn restart_uses_saved_state_while_reset_layout_uses_none_and_keeps_saved_state() {
    // Restart after failure restores the last saved state.
    let mut app = App::new("plain-restart", true);
    let (key, _, right) = app.two_charts();
    app.draw(key);
    app.click(key, "ETH 1h");
    assert!(app.host.save_shell_state());
    assert!(app.host.shell_command(WindowId(key.0), "break"));
    app.draw(key);
    assert!(app.host.shell_failure().is_some());

    // Click Restart button in the host bar.
    app.click(key, "Restart");
    assert_eq!(app.host.shell_failure(), None);
    assert!(app.shows(key, "All"), "shell resumed arranging window");
    assert!(
        !app.has_divider(key),
        "Restart restored ETH alone from saved state"
    );
    app.input(key, &press(100.0, 200.0));
    assert_eq!(app.focus(key), Some(right));

    // Reset layout starts with None when bad saved state makes Start fail, leaving the old state
    // in the session map until the next save.
    let mut bad = App::new("plain-reset-layout", false);
    let (key, _, _) = bad.two_charts();
    let corrupt = vec![1, 2, 3];
    let theme = bad.theme.clone();
    bad.host
        .start_shell(SHELL, Some(corrupt.clone()), &theme, None)
        .unwrap();
    bad.host
        .shell_installed(&Commands::default(), &Keymap::default(), &[]);
    assert!(bad.host.shell_failure().is_some());
    bad.draw(key);

    // Clicking Restart retries with the corrupt saved state and fails again.
    bad.click(key, "Restart");
    assert!(
        bad.host.shell_failure().is_some(),
        "Restart keeps using saved state"
    );

    // Clicking Reset layout starts with None and succeeds, while leaving corrupt state in map.
    bad.click(key, "Reset layout");
    assert_eq!(
        bad.host.shell_failure(),
        None,
        "Reset layout succeeds with None state"
    );
    assert_eq!(
        bad.host.shell_state(SHELL),
        Some(corrupt.as_slice()),
        "old state stays in session map until the next save"
    );
    assert!(
        bad.has_divider(key),
        "shell running with clean default layout"
    );

    // Public `restart_shell` / `reset_shell_layout` return false when no shell is active.
    let mut idle = App::new("plain-idle-relaunch", false);
    let commands = Commands::default();
    let keymap = Keymap::default();
    let ctx = ShellContext::new(&idle.theme, &commands, &keymap, &[]);
    assert!(!idle.host.restart_shell(&ctx).unwrap());
    assert!(!idle.host.reset_shell_layout(&ctx).unwrap());
}

#[test]
fn plain_window_charts_tab_keeps_dividers_and_chart_input() {
    let mut app = App::new("plain-tabs-charts", true);
    let (key, left, right) = app.two_charts();
    app.host.stop_shell();
    app.draw(key);

    assert!(app.has_divider(key));
    let bar = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .bar_rect();
    let divider_y = bar.y + bar.height + 100.0;
    let _hover = app.input(key, &moved(400.0, divider_y));
    assert_eq!(app.windows.cursor(key), Cursor::ResizeLeftRight);
    let _grab = app.input(key, &press(400.0, divider_y));
    let _drag = app.input(key, &moved(300.0, divider_y));
    let _drop = app.input(key, &release(300.0, divider_y));
    let _click_right = app.input(key, &press(350.0, divider_y));
    assert_eq!(app.focus(key), Some(right));
    let _click_left = app.input(key, &press(100.0, divider_y));
    assert_eq!(app.focus(key), Some(left));
}

#[test]
fn plain_window_panel_tabs_route_input_and_fall_back_on_close_or_move() {
    let mut app = App::new("plain-tabs-panels", true);
    let (key, _, _) = app.two_charts();
    let (other_win, _) = app.chart_window();
    let panel1 = app.panel(key);
    let panel2 = app.panel(key);
    app.host.stop_shell();
    let drawn = app.draw(key);
    let bar = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .bar_rect();
    let body_y = bar.y + bar.height + 100.0;

    let panel_tabs: Vec<Point> = labels(&drawn)
        .into_iter()
        .filter_map(|(text, pt)| (text == "test.panel").then_some(pt))
        .collect();
    assert_eq!(panel_tabs.len(), 2, "one tab per panel");
    app.inputs(panel1);
    app.inputs(panel2);
    let _ = app.input(key, &press(panel_tabs[0].x, panel_tabs[0].y));
    let _ = app.input(key, &release(panel_tabs[0].x, panel_tabs[0].y));
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), Some(panel1));
    assert!(!app.has_divider(key));

    let drawn_p1 = app.draw(key);
    assert!(texts(&drawn_p1).contains(&"Clicks".to_owned()));
    app.inputs(panel1);
    let _ = app.input(key, &press(200.0, body_y));
    let _ = app.input(key, &release(200.0, body_y));
    let _ = app.input(key, &key_press(Key::Character("a".into())));
    let _ = app
        .windows
        .text(&mut app.host, key, TextEvent::Commit("hi".into()));
    assert!(app.inputs(panel1) >= 3);
    assert_eq!(app.inputs(panel2), 0);

    let p2_tab = labels(&drawn_p1)
        .into_iter()
        .find_map(|(text, pt)| (text == "test.panel").then_some(pt))
        .unwrap();
    let _ = app.input(key, &touch(TouchPhase::Started, 7, p2_tab.x, p2_tab.y));
    let _ = app.input(key, &touch(TouchPhase::Ended, 7, p2_tab.x, p2_tab.y));
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), Some(panel2));
    app.draw(key);
    app.inputs(panel2);
    let _ = app.input(key, &press(200.0, body_y));
    assert!(app.inputs(panel2) >= 1);

    app.windows.close_panel(&mut app.host, key, panel2).unwrap();
    assert!(app.has_divider(key));
    app.click(key, "Clicks");
    assert!(!app.has_divider(key));
    app.windows
        .move_panel(&mut app.host, panel1, other_win)
        .unwrap();
    assert!(app.has_divider(key));
}

#[test]
fn a_panel_hears_of_a_release_that_the_open_shells_menu_takes() {
    let mut app = App::new("plain-menu-release", true);
    let (key, _) = app.chart_window();
    let panel = app.panel(key);
    app.host.stop_shell();
    app.draw(key);
    app.click(key, "test.panel");
    app.draw(key);
    app.inputs(panel);
    let _ = app.input(key, &press(200.0, 300.0));
    assert!(app.inputs(panel) >= 1, "the button is down in the panel");
    let _ = app.input(key, &ctrl_shift_f12(KeyState::Pressed));
    assert!(app.windows.shells_menu_open(key));
    app.draw(key);
    app.inputs(panel);
    let _ = app.input(key, &release(200.0, 300.0));
    assert_eq!(app.inputs(panel), 1, "that the pointer left");
}

#[test]
fn shells_dropdown_swaps_shells_and_blocks_input_behind_popover() {
    let mut app = App::new("plain-dropdown-swap", true);
    load_shell_b(&mut app);
    let (key, _, _) = app.two_charts();
    let panel = app.panel(key);
    app.draw(key);
    assert!(app.host.shell_command(WindowId(key.0), "break"));
    app.draw(key);
    app.click(key, "Clicks");
    app.draw(key);
    app.inputs(panel);

    app.click(key, SHELL);
    assert!(app.windows.shells_menu_open(key));
    let drawn = app.draw(key);
    assert!(
        app.windows
            .window(key)
            .unwrap()
            .panel_state
            .plain
            .popover_rect()
            .is_some()
    );

    let wheel = Input::Wheel(WheelEvent {
        point: Point::new(200.0, 250.0),
        delta: WheelDelta::Lines { x: 0.0, y: 1.0 },
        modifiers: Modifiers::NONE,
    });
    assert!(app.input(key, &wheel).used);
    assert!(app.input(key, &moved(200.0, 250.0)).used);
    assert!(app.input(key, &key_press(Key::Character("z".into()))).used);
    assert_eq!(app.inputs(panel), 0);

    let pick_b = popover_label(&drawn, SHELL_B);
    let r_pick = app.input(key, &press(pick_b.x, pick_b.y));
    assert!(r_pick.used && r_pick.redraw);
    assert_eq!(app.host.shell(), Some(SHELL_B));
    assert_eq!(app.host.shell_failure(), None);
    assert!(!app.windows.shells_menu_open(key));
    assert_eq!(
        app.windows.take_shell_effects(),
        vec![ShellEffect::ShellChanged(ShellChoice::Plugin(
            SHELL_B.to_owned()
        ))]
    );
    assert!(app.shows(key, "All"));
}

#[test]
fn shells_dropdown_picks_none_and_dismisses_on_focus_loss_or_outside_click() {
    let mut app = App::new("plain-dropdown-none", true);
    let (key, left, right) = app.two_charts();
    app.draw(key);

    let _ = app.input(key, &ctrl_shift_f12(KeyState::Pressed));
    assert!(app.windows.shells_menu_open(key));
    let drawn = app.draw(key);
    let pick_none = popover_label(&drawn, "None");
    let _ = app.input(key, &press(pick_none.x, pick_none.y));
    assert_eq!(app.host.shell(), None);
    assert_eq!(app.host.shell_choice(), ShellChoice::None);
    assert_eq!(
        app.windows.take_shell_effects(),
        vec![ShellEffect::ShellChanged(ShellChoice::None)]
    );

    // Losing OS focus closes an open dropdown cleanly.
    app.click(key, "None");
    assert!(app.windows.shells_menu_open(key));
    let _ = app.windows.set_focused(&mut app.host, key, false);
    assert!(!app.windows.shells_menu_open(key));

    // Clicking outside closes the dropdown without leaking to charts underneath.
    let _ = app.input(key, &press(100.0, 200.0));
    assert_eq!(app.focus(key), Some(left));
    app.click(key, "None");
    assert!(app.windows.shells_menu_open(key));
    let dismiss = app.input(key, &press(600.0, 200.0));
    assert!(dismiss.used && dismiss.redraw);
    assert!(!app.windows.shells_menu_open(key));
    assert_eq!(
        app.focus(key),
        Some(left),
        "dismissing click did not leak to right chart ({right:?})"
    );
}

#[test]
fn escape_hatch_chord_title_bar_and_system_menu_break_through_cover_all_shell() {
    let mut app = App::new("plain-escape-entries", true);
    let (key, _, _) = app.two_charts();
    app.windows
        .set_title_bar(key, Some(rect(100.0, 0.0, 400.0, 30.0)))
        .unwrap();
    assert!(app.windows.shell_command(&mut app.host, key, "cover-all"));
    app.draw(key);
    assert!(!app.has_divider(key));
    drop(app.host.take_shell_inputs());

    // 1. Default Ctrl+Shift+F12 opens plain window + Shells menu; shell sees nothing.
    let opened = app.input(key, &ctrl_shift_f12(KeyState::Pressed));
    assert!(opened.used && opened.redraw);
    let rep = app.input(key, &ctrl_shift_f12(KeyState::Repeated));
    assert!(rep.used && !rep.redraw);
    let rel = app.input(key, &ctrl_shift_f12(KeyState::Released));
    assert!(rel.used && !rel.redraw);
    assert!(app.host.take_shell_inputs().is_empty());
    assert!(app.windows.shells_menu_open(key));
    assert!(app.has_divider(key));

    // Keyboard Escape closes dropdown first, second Escape returns to running shell.
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    assert!(!app.windows.shells_menu_open(key) && app.has_divider(key));
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    assert!(!app.has_divider(key));

    // 2. Title-bar `Shells` entry works while `cover-all` runs; picking current shell returns.
    app.draw(key);
    let btn = app.windows.title_bar_shells_rect(key).unwrap();
    let btn_pt = Point::new(btn.x + btn.width * 0.5, btn.y + btn.height * 0.5);
    let _ = app.input(key, &moved(btn_pt.x, btn_pt.y));
    assert_eq!(app.windows.cursor(key), Cursor::Hand);
    let clicked = app.input(key, &press(btn_pt.x, btn_pt.y));
    assert!(clicked.used && clicked.redraw && app.windows.shells_menu_open(key));
    let drawn = app.draw(key);
    let current = popover_label(&drawn, SHELL);
    let _ = app.input(key, &press(current.x, current.y));
    assert!(!app.windows.shells_menu_open(key) && !app.has_divider(key));

    // 3. System-menu hook `open_shells_menu` opens plain window; Return exits it.
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    assert!(app.windows.shells_menu_open(key) && app.has_divider(key));
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    app.click(key, "Return");
    assert!(!app.has_divider(key));
    assert!(
        !app.windows
            .open_shells_menu(&mut app.host, crate::WindowKey(99))
    );
}

#[test]
fn custom_shell_chord_keyboard_recovery_and_title_bar_fallback_placement() {
    let mut app = App::new("plain-escape-custom", true);
    load_shell_b(&mut app);
    let (key, _, _) = app.two_charts();
    app.draw(key);

    let custom = Chord {
        modifiers: Modifiers {
            alt: true,
            ..Modifiers::NONE
        },
        primary: false,
        key: ChordKey::Named(NamedKey::F10),
    };
    app.windows.set_shell_chord(custom.clone());
    assert_eq!(app.windows.reserved_chords().shells, custom);
    let _ = app.input(key, &ctrl_shift_f12(KeyState::Pressed));
    assert!(!app.windows.shells_menu_open(key));
    let opened = app.input(
        key,
        &key_with(NamedKey::F10, Modifiers::ALT, KeyState::Pressed),
    );
    assert!(opened.used && opened.redraw && app.windows.shells_menu_open(key));

    // Keyboard recovery without mouse: ArrowDown to SHELL_B then Enter swaps cleanly.
    let _ = app.input(key, &key_press(Key::Named(NamedKey::ArrowDown)));
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Enter)));
    assert_eq!(app.host.shell(), Some(SHELL_B));
    assert_eq!(
        app.windows.take_shell_effects(),
        vec![ShellEffect::ShellChanged(ShellChoice::Plugin(
            SHELL_B.to_owned()
        ))]
    );

    // Title-bar Shells entry falls back to left strip or right edge when right strip has no room.
    app.windows
        .set_title_bar(key, Some(rect(300.0, 0.0, 490.0, 30.0)))
        .unwrap();
    app.draw(key);
    let left_btn = app.windows.title_bar_shells_rect(key).unwrap();
    assert!(left_btn.x + left_btn.width <= 300.0, "{left_btn:?}");
    app.windows
        .set_title_bar(key, Some(rect(0.0, 0.0, 800.0, 30.0)))
        .unwrap();
    app.draw(key);
    let full_btn = app.windows.title_bar_shells_rect(key).unwrap();
    assert!(full_btn.width > 0.0 && full_btn.height > 0.0);
}

#[test]
fn cycle_focus_leaves_the_plain_menu_and_visits_only_the_active_tab() {
    let mut app = App::new("cycle-focus-plain", true);
    let (key, _) = app.chart_window();
    let panel1 = app.panel(key);
    let hidden = app.panel(key);
    app.host.stop_shell();
    app.draw(key);
    app.click(key, "test.panel");
    app.draw(key);
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), Some(panel1));
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    for redraw in [true, false] {
        assert_eq!(
            app.input(key, &key_press(Key::Named(NamedKey::F6))).redraw,
            redraw
        );
        assert_eq!(app.windows.window(key).unwrap().panel_focus(), Some(panel1));
    }
    assert!(!app.windows.shells_menu_open(key));
    assert_eq!(app.inputs(hidden), 0);
}

#[test]
fn cycle_focus_takes_the_keyboard_from_the_shell_and_preserves_the_chart() {
    let mut app = App::new("cycle-focus-shell", true);
    let (key, _, right) = app.two_charts();
    let panel = app.panel(key);
    app.draw(key);
    for target in [KeyboardTarget::Chart(right), KeyboardTarget::Shell] {
        app.windows
            .set_keyboard_target(&mut app.host, key, target)
            .unwrap();
    }
    drop(app.host.take_shell_inputs());
    app.inputs(panel);
    for state in [KeyState::Pressed, KeyState::Repeated, KeyState::Released] {
        let routed = app.input(key, &key_with(NamedKey::F6, Modifiers::SHIFT, state));
        assert!(routed.used);
        assert_eq!(routed.redraw, state == KeyState::Pressed);
        assert_eq!(app.windows.window(key).unwrap().panel_focus(), Some(panel));
    }
    assert_eq!(
        app.host.take_shell_inputs(),
        [Event::Text(TextEvent::FocusLost)]
    );
    assert_eq!(app.inputs(panel), 1);
    assert!(app.input(key, &key_press(Key::Named(NamedKey::F6))).redraw);
    assert_eq!(
        app.windows.window(key).unwrap().keyboard_target(),
        Some(KeyboardTarget::Chart(right))
    );
    assert_eq!(app.inputs(panel), 1);
    assert!(app.windows.take_shell_effects().is_empty());
}

#[test]
fn cycle_focus_reaches_the_chart_the_shell_shows_alone() {
    let mut app = App::new("cycle-focus-chart-tab", true);
    let (key, _, right) = app.two_charts();
    app.click(key, "ETH 1h");
    app.draw(key);
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Shell)
        .unwrap();
    assert!(app.input(key, &key_press(Key::Named(NamedKey::F6))).redraw);
    let target = app.windows.window(key).unwrap().keyboard_target();
    assert_eq!(target, Some(KeyboardTarget::Chart(right)));
}

#[test]
fn cycle_focus_without_panels_moves_from_the_shell_to_the_chart() {
    let mut app = App::new("cycle-focus-empty", true);
    let (key, chart) = app.chart_window();
    app.draw(key);
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Shell)
        .unwrap();
    drop(app.host.take_shell_inputs());
    for (modifiers, redraw) in [(Modifiers::NONE, true), (Modifiers::SHIFT, false)] {
        let routed = app.input(key, &key_with(NamedKey::F6, modifiers, KeyState::Pressed));
        assert!(routed.used);
        assert_eq!(routed.redraw, redraw);
    }
    assert_eq!(
        app.host.take_shell_inputs(),
        [Event::Text(TextEvent::FocusLost)]
    );
    assert_eq!(
        app.windows.window(key).unwrap().keyboard_target(),
        Some(KeyboardTarget::Chart(chart))
    );
}

#[test]
fn cycle_focus_respects_remapping_and_existing_reservations() {
    let mut app = App::new("cycle-focus-remap", true);
    let (key, _) = app.chart_window();
    let panel = app.panel(key);
    app.draw(key);
    app.windows.set_primary_modifier(PrimaryModifier::Control);
    let mut chords = ReservedChords::default();
    chords.inspect = Some(chords.focus_next.clone());
    app.windows.set_reserved_chords(chords.clone());
    let f6 = key_press(Key::Named(NamedKey::F6));
    assert!(app.input(key, &f6).used);
    assert_eq!(
        app.windows.take_shell_effects(),
        [ShellEffect::Reserved {
            window: key,
            action: ReservedAction::Inspect
        }]
    );
    chords.inspect = None;
    chords.focus_next = primary_chord("j", Modifiers::NONE);
    chords.focus_previous = primary_chord("k", Modifiers::NONE);
    app.windows.set_reserved_chords(chords);
    assert!(!app.input(key, &f6).used);
    for (ch, target) in [("j", Some(panel)), ("k", None)] {
        let routed = app.input(key, &char_with(ch, Modifiers::CONTROL, KeyState::Pressed));
        assert!(routed.used && routed.redraw);
        assert_eq!(app.windows.window(key).unwrap().panel_focus(), target);
    }
}

fn primary_chord(ch: &str, modifiers: Modifiers) -> Chord {
    Chord {
        modifiers,
        primary: true,
        key: ChordKey::Character(ch.into()),
    }
}

#[test]
fn host_reserved_chords_intercept_before_shell_and_emit_effect_on_press_only() {
    let mut app = App::new("plain-reserved-chords", true);
    let (key, _) = app.chart_window();
    app.draw(key);
    app.windows
        .set_keyboard_target(&mut app.host, key, KeyboardTarget::Shell)
        .unwrap();
    drop(app.host.take_shell_inputs());

    app.windows.set_primary_modifier(PrimaryModifier::Control);
    app.windows.set_reserved_chords(ReservedChords {
        save: Some(primary_chord("s", Modifiers::NONE)),
        settings: Some(primary_chord(",", Modifiers::NONE)),
        panic: Some(primary_chord("x", Modifiers::SHIFT)),
        shells: default_shell_chord(),
        inspect: None,
        ..ReservedChords::default()
    });
    let ctrl_shift = Modifiers {
        shift: true,
        control: true,
        ..Modifiers::NONE
    };
    for (ch, mods, expected) in [
        ("s", Modifiers::CONTROL, ReservedAction::Save),
        (",", Modifiers::CONTROL, ReservedAction::Settings),
        ("x", ctrl_shift, ReservedAction::Panic),
    ] {
        for state in [KeyState::Pressed, KeyState::Repeated, KeyState::Released] {
            assert!(app.input(key, &char_with(ch, mods, state)).used);
        }
        assert_eq!(
            app.windows.take_shell_effects(),
            vec![ShellEffect::Reserved {
                window: key,
                action: expected,
            }]
        );
    }
    assert!(app.host.take_shell_inputs().is_empty());

    // Switching primary modifier to Meta makes Meta+S trigger Save while Ctrl+S passes through
    // (kills `set_primary_modifier` mutants on both macOS and Linux/Windows).
    app.windows.set_primary_modifier(PrimaryModifier::Meta);
    assert!(
        app.input(key, &char_with("s", Modifiers::META, KeyState::Pressed))
            .used
    );
    assert_eq!(
        app.windows.take_shell_effects(),
        vec![ShellEffect::Reserved {
            window: key,
            action: ReservedAction::Save,
        }]
    );
    let _ = app.input(key, &char_with("s", Modifiers::CONTROL, KeyState::Pressed));
    assert_eq!(app.host.take_shell_inputs().len(), 1);
    assert!(app.windows.take_shell_effects().is_empty());
}

#[test]
fn reserved_commands_stay_out_of_installed_and_action_for_checks_pressed() {
    let app = App::new("plain-reserved-installed", true);
    let commands = Commands {
        commands: vec![
            AppCommand::new("save", "Save"),
            AppCommand::new("settings", "Settings"),
            AppCommand::new("panic", "Panic"),
            AppCommand::new("toggle", "Toggle"),
        ],
        keybindings: Vec::new(),
        menu: vec![achart_abi::commands::MenuEntry {
            context: MenuContext::Chart,
            command: "save".into(),
        }],
    };
    let keymap = Keymap::new(&commands, &[], &KeyOverrides::default());
    let installed = app
        .host
        .installed(&commands, &keymap, &["save", "settings", "panic"]);
    let app_cmds: Vec<&str> = installed
        .commands
        .iter()
        .filter(|c| c.plugin.is_none())
        .map(|c| c.id.as_str())
        .collect();
    assert_eq!(app_cmds, vec!["toggle"]);

    let chords = ReservedChords {
        save: Some(Chord {
            modifiers: Modifiers::NONE,
            primary: true,
            key: ChordKey::Character("s".into()),
        }),
        ..ReservedChords::default()
    };
    let down = KeyEvent {
        key: Key::Character("s".into()),
        unmodified: Key::Character("s".into()),
        state: KeyState::Pressed,
        modifiers: Modifiers::CONTROL,
    };
    let up = KeyEvent {
        state: KeyState::Released,
        ..down.clone()
    };
    assert_eq!(
        chords.action_for(&down, PrimaryModifier::Control),
        Some(ReservedAction::Save)
    );
    assert_eq!(chords.action_for(&up, PrimaryModifier::Control), None);
    assert_eq!(
        chords.matches(&up, PrimaryModifier::Control),
        Some(ReservedAction::Save)
    );
    let _ = SIZE;
}

#[test]
fn public_restart_and_reset_layout_relaunch_active_shell_and_record_theme() {
    const THEME_CHECK_MANIFEST: StaticManifest = StaticManifest {
        id: "test.theme_check",
        version: "0.1.0",
        roles: &[Role::Shell],
        permissions: &[],
        ..StaticManifest::BLANK
    };

    let mut app = App::new("plain-public-relaunch", true);
    let (key, _, right) = app.two_charts();
    app.draw(key);
    app.click(key, "ETH 1h");
    assert!(app.host.save_shell_state());
    assert!(app.host.shell_command(WindowId(key.0), "break"));
    app.draw(key);

    let theme = app.theme.clone();
    let commands = Commands::default();
    let keymap = Keymap::default();
    let ctx = ShellContext::new(&theme, &commands, &keymap, &[]);
    assert!(app.host.restart_shell(&ctx).unwrap());
    assert_eq!(app.host.shell_failure(), None);
    app.draw(key);
    app.input(key, &press(100.0, 200.0));
    assert_eq!(app.focus(key), Some(right));

    let corrupt = vec![9, 8, 7];
    app.host.set_shell_state(SHELL, Some(corrupt.clone()));
    assert!(app.host.reset_shell_layout(&ctx).unwrap());
    assert_eq!(app.host.shell_failure(), None);
    assert_eq!(app.host.shell_state(SHELL), Some(corrupt.as_slice()));
    assert!(app.has_divider(key));

    // Drawing in plain mode records the latest theme so an in-place swap sends it once.
    let manifest = THEME_CHECK_MANIFEST
        .encode::<{ THEME_CHECK_MANIFEST.encoded_len() }>()
        .unwrap();
    let done = ShellResponse::Done.encode().unwrap();
    let empty_view = ShellResponse::Viewed(ShellViewed::default())
        .encode()
        .unwrap();
    // The View that shows no chart gives the shell the keyboard, so it hears of that in between.
    let handled = ShellResponse::Handled(Handled::default()).encode().unwrap();
    let answers = [&done[..], &done, &empty_view, &handled, &empty_view];
    let wasm = scripted_shell_wasm(&manifest, &answers);
    let mut themed = App::new("plain-record-theme", false);
    themed.host.load_plugin(&wasm, &[]).unwrap();
    themed.host.stop_shell();
    let (k, _) = themed.chart_window();
    let mut layer = Layer::new("custom");
    let text_md = Token::Length(LengthToken::TextMd);
    layer.set(text_md, Value::parse_for(text_md.kind(), "22").unwrap());
    themed.theme = themed.theme.with(layer);
    themed.draw(k);
    themed.click(k, "None");
    let drawn = themed.draw(k);
    let pick = popover_label(&drawn, "test.theme_check");
    let _ = themed.input(k, &press(pick.x, pick.y));
    themed.draw(k);
    assert_eq!(themed.host.shell_failure(), None);
}

#[test]
fn plain_bar_hover_leave_resize_and_mark_all_stale_update_windows() {
    let mut app = App::new("plain-bar-redraw-resize", true);
    let (w1, _) = app.chart_window();
    let (w2, _) = app.chart_window();
    let panel1 = app.panel(w1);
    let panel2 = app.panel(w1);
    app.host.stop_shell();
    app.draw(w1);
    app.draw(w2);

    // Leaving the bar after hovering a button propagates `bar_left_redraw` through `Windows::input`.
    let btn = app.label(w1, "None");
    let hover = app.input(w1, &moved(btn.x, btn.y));
    assert!(hover.used && hover.redraw);
    let left = Input::Pointer(PointerEvent {
        action: PointerAction::Left,
        point: Point::new(0.0, 0.0),
        modifiers: Modifiers::NONE,
    });
    assert!(app.input(w1, &left).redraw);

    // Switching panel2 -> panel1 verifies `BarModel::of` selected_tab offset (`index + 1`).
    let drawn = app.draw(w1);
    let tabs: Vec<Point> = labels(&drawn)
        .into_iter()
        .filter_map(|(text, pt)| (text == "test.panel").then_some(pt))
        .collect();
    let _ = app.input(w1, &press(tabs[1].x, tabs[1].y));
    let _ = app.input(w1, &release(tabs[1].x, tabs[1].y));
    assert_eq!(app.windows.window(w1).unwrap().panel_focus(), Some(panel2));
    app.draw(w1);
    let _ = app.input(w1, &press(tabs[0].x, tabs[0].y));
    let _ = app.input(w1, &release(tabs[0].x, tabs[0].y));
    assert_eq!(app.windows.window(w1).unwrap().panel_focus(), Some(panel1));

    // Resizing before draw runs `prepare_plain_layout` so the panel draws at the smaller height.
    app.draw(w1);
    let small = app
        .windows
        .draw_window(&mut app.host, w1, LogicalSize::new(800, 260), &app.theme)
        .unwrap();
    let Some(Command::Clip {
        rect: panel_rect, ..
    }) = small.first()
    else {
        panic!("expected panel Clip first in {small:?}");
    };
    assert!(panel_rect.height < 260.0, "{panel_rect:?}");

    // Failed Restart marks all windows stale even though running shell and plain mode stayed equal.
    let mut bad = App::new("plain-stale-all", false);
    let (a, _) = bad.chart_window();
    let (b, _) = bad.chart_window();
    let theme = bad.theme.clone();
    bad.host
        .start_shell(SHELL, Some(vec![1, 2]), &theme, None)
        .unwrap();
    bad.draw(a);
    bad.draw(b);
    assert!(!bad.windows.follow_shell(&bad.host));
    bad.click(a, "Restart");
    assert!(bad.windows.follow_shell(&bad.host));
}

#[test]
fn title_bar_shells_input_filters_pointer_wheel_touch_and_clears_when_removed() {
    let mut app = App::new("plain-title-bar-input", true);
    let (key, _) = app.chart_window();
    app.windows
        .set_title_bar(key, Some(rect(100.0, 0.0, 400.0, 30.0)))
        .unwrap();
    app.draw(key);
    let btn = app.windows.title_bar_shells_rect(key).unwrap();
    let inside = Point::new(btn.x + btn.width * 0.5, btn.y + btn.height * 0.5);
    let outside = Point::new(200.0, 200.0);

    // Pointer Left at button rect does not set Hand cursor or consume.
    let leave = Input::Pointer(PointerEvent {
        action: PointerAction::Left,
        point: inside,
        modifiers: Modifiers::NONE,
    });
    let _ = app.input(key, &leave);
    assert_ne!(app.windows.cursor(key), Cursor::Hand);
    // Pointer move outside button does not open menu or set Hand cursor.
    let _ = app.input(key, &moved(outside.x, outside.y));
    assert!(!app.windows.shells_menu_open(key));

    // Wheel inside button is consumed without reaching shell; outside passes through.
    drop(app.host.take_shell_inputs());
    let wheel_in = Input::Wheel(WheelEvent {
        point: inside,
        delta: WheelDelta::Lines { x: 0.0, y: 1.0 },
        modifiers: Modifiers::NONE,
    });
    let rw = app.input(key, &wheel_in);
    assert!(rw.used && !rw.redraw);
    assert!(app.host.take_shell_inputs().is_empty());
    let wheel_out = Input::Wheel(WheelEvent {
        point: outside,
        delta: WheelDelta::Lines { x: 0.0, y: 1.0 },
        modifiers: Modifiers::NONE,
    });
    assert!(!app.input(key, &wheel_out).used);

    // Touch Moved inside or Started outside does not open; Started inside opens menu.
    let t_move = app.input(key, &touch(TouchPhase::Moved, 1, inside.x, inside.y));
    assert!(t_move.used && !t_move.redraw && !app.windows.shells_menu_open(key));
    let _ = app.input(key, &touch(TouchPhase::Started, 2, outside.x, outside.y));
    assert!(!app.windows.shells_menu_open(key));
    let t_open = app.input(key, &touch(TouchPhase::Started, 3, inside.x, inside.y));
    assert!(t_open.used && t_open.redraw && app.windows.shells_menu_open(key));

    // Returning, redrawing to show the button again, then clearing `title_bar` clears its rect.
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    app.draw(key);
    assert!(app.windows.title_bar_shells_rect(key).is_some());
    app.windows.set_title_bar(key, None).unwrap();
    app.draw(key);
    assert_eq!(app.windows.title_bar_shells_rect(key), None);
}

#[test]
fn open_dropdown_handles_secondary_clicks_and_touch_under_title_bar() {
    let mut app = App::new("plain-dropdown-modes", true);
    load_shell_b(&mut app);
    let (key, _, _) = app.two_charts();
    app.windows
        .set_title_bar(key, Some(rect(0.0, 0.0, 800.0, 40.0)))
        .unwrap();
    app.draw(key);

    assert!(app.windows.open_shells_menu(&mut app.host, key));
    app.draw(key);
    let plain = &app.windows.window(key).unwrap().panel_state.plain;
    let pop = plain.popover_rect().unwrap();
    let bar = plain.bar_rect();
    let sec = |pt: Point| {
        Input::Pointer(PointerEvent {
            action: PointerAction::Pressed(Button::Secondary),
            point: pt,
            modifiers: Modifiers::NONE,
        })
    };
    let s_pop = app.input(key, &sec(Point::new(pop.x + 5.0, pop.y + 5.0)));
    assert!(s_pop.used && !s_pop.redraw && app.windows.shells_menu_open(key));
    let s_bar = app.input(key, &sec(Point::new(bar.x + 10.0, bar.y + 10.0)));
    assert!(s_bar.used && !s_bar.redraw && app.windows.shells_menu_open(key));
    let s_out = app.input(key, &sec(Point::new(100.0, 400.0)));
    assert!(s_out.used && s_out.redraw && !app.windows.shells_menu_open(key));
    assert!(app.has_divider(key));

    assert!(app.windows.open_shells_menu(&mut app.host, key));
    let drawn = app.draw(key);
    let cur = popover_label(&drawn, SHELL);
    let _ = app.input(key, &moved(cur.x, cur.y));
    assert!(app.windows.shells_menu_open(key) && app.has_divider(key));
    let _ = app.input(key, &press(100.0, 400.0));
    assert!(!app.windows.shells_menu_open(key) && app.has_divider(key));
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    let drawn = app.draw(key);
    let pick_b = popover_label(&drawn, SHELL_B);
    let _ = app.input(key, &press(pick_b.x, pick_b.y));
    assert_eq!(app.host.shell(), Some(SHELL_B));

    assert!(app.windows.open_shells_menu(&mut app.host, key));
    let drawn = app.draw(key);
    let cur = popover_label(&drawn, SHELL_B);
    let _ = app.input(key, &touch(TouchPhase::Moved, 4, cur.x, cur.y));
    assert!(app.windows.shells_menu_open(key) && app.has_divider(key));
    let t_out = app.input(key, &touch(TouchPhase::Started, 5, 100.0, 400.0));
    let _ = app.input(key, &touch(TouchPhase::Ended, 5, 100.0, 400.0));
    assert!(
        t_out.used && t_out.redraw && !app.windows.shells_menu_open(key) && app.has_divider(key)
    );
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    let drawn = app.draw(key);
    let pick_a = popover_label(&drawn, SHELL);
    let _ = app.input(key, &touch(TouchPhase::Started, 6, pick_a.x, pick_a.y));
    let _ = app.input(key, &touch(TouchPhase::Ended, 6, pick_a.x, pick_a.y));
    assert_eq!(app.host.shell(), Some(SHELL));
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    let drawn = app.draw(key);
    let cur = popover_label(&drawn, SHELL);
    let _ = app.input(key, &touch(TouchPhase::Started, 7, cur.x, cur.y));
    assert!(!app.windows.shells_menu_open(key) && !plain_active(&app, key));
}

#[test]
fn open_dropdown_keys_and_none_mode_reselect_stay_consistent() {
    let mut app = App::new("plain-dropdown-keys", true);
    load_shell_b(&mut app);
    let (key, _, _) = app.two_charts();
    app.draw(key);

    assert!(app.windows.open_shells_menu(&mut app.host, key));
    app.draw(key);
    // ArrowDown redraws without acting; Released Enter leaves open; Pressed Enter on current exits.
    let down = app.input(key, &key_press(Key::Named(NamedKey::ArrowDown)));
    assert!(down.used && down.redraw);
    let _ = app.input(key, &key_press(Key::Named(NamedKey::ArrowUp)));
    let rel_enter = key_with(NamedKey::Enter, Modifiers::NONE, KeyState::Released);
    let _ = app.input(key, &rel_enter);
    assert!(app.windows.shells_menu_open(key) && app.has_divider(key));
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Enter)));
    assert!(!app.windows.shells_menu_open(key) && !plain_active(&app, key));

    // In `None` mode, re-selecting "None" via pointer, touch or key never calls `exit_plain_escape`
    // (which would mark windows stale for `follow_shell`).
    app.host.stop_shell();
    app.draw(key);
    assert!(!app.windows.follow_shell(&app.host));
    app.click(key, "None");
    let drawn = app.draw(key);
    let none_pt = popover_label(&drawn, "None");
    let _ = app.input(key, &press(none_pt.x, none_pt.y));
    assert!(!app.windows.follow_shell(&app.host));

    app.click(key, "None");
    let drawn = app.draw(key);
    let none_pt = popover_label(&drawn, "None");
    let _ = app.input(key, &touch(TouchPhase::Started, 9, none_pt.x, none_pt.y));
    let _ = app.input(key, &touch(TouchPhase::Ended, 9, none_pt.x, none_pt.y));
    assert!(!app.windows.follow_shell(&app.host));

    app.click(key, "None");
    app.draw(key);
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Enter)));
    assert!(!app.windows.follow_shell(&app.host));
}

#[test]
fn closed_bar_pointer_and_touch_respect_drags_and_focus() {
    let mut app = App::new("plain-closed-bar-ptr", true);
    let (key, _, _) = app.two_charts();
    app.windows
        .set_title_bar(key, Some(rect(0.0, 0.0, 800.0, 40.0)))
        .unwrap();
    app.draw(key);

    app.host.stop_shell();
    app.draw(key);
    let bar = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .bar_rect();
    assert!(
        !app.input(key, &key_press(Key::Named(NamedKey::Escape)))
            .redraw
    );
    let div_y = bar.y + bar.height + 100.0;
    let _ = app.input(key, &press(400.0, div_y));
    let _ = app.input(key, &moved(300.0, bar.y + 5.0));
    assert!(app.windows.window(key).unwrap().divider_drag.is_some());
    let _ = app.input(key, &release(300.0, bar.y + 5.0));

    let theme = app.theme.clone();
    app.host.start_shell(SHELL, None, &theme, None).unwrap();
    app.draw(key);
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    app.draw(key);
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    let _ = app.input(key, &touch(TouchPhase::Moved, 1, 200.0, 300.0));
    assert!(
        !app.input(key, &touch(TouchPhase::Moved, 2, bar.x + 5.0, bar.y + 5.0))
            .used
    );
    // Outside Moved left bar focus intact so Enter still reopens the dropdown.
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Enter)));
    assert!(app.windows.shells_menu_open(key));
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    // Outside Started clears bar focus so Enter does not reopen the dropdown.
    let _ = app.input(key, &touch(TouchPhase::Started, 3, 200.0, 300.0));
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Enter)));
    assert!(!app.windows.shells_menu_open(key));

    let ret = app.label(key, "Return");
    let ts = app.input(key, &touch(TouchPhase::Started, 4, ret.x, ret.y));
    assert!(ts.used && ts.redraw);
    let te = app.input(key, &touch(TouchPhase::Ended, 4, ret.x, ret.y));
    assert!(te.used && te.redraw && !plain_active(&app, key));

    assert!(app.windows.open_shells_menu(&mut app.host, key));
    app.draw(key);
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    let ret = app.label(key, "Return");
    let _ = app.input(key, &press(ret.x, ret.y));
    let rel = app.input(key, &release(ret.x, ret.y));
    assert!(rel.used && rel.redraw && !plain_active(&app, key));
}

#[test]
fn closed_bar_keys_handle_escape_panel_focus_and_return_activation() {
    let mut app = App::new("plain-closed-bar-keys", true);
    let (key, _, _) = app.two_charts();
    let panel = app.panel(key);
    app.draw(key);

    assert!(app.windows.open_shells_menu(&mut app.host, key));
    app.draw(key);
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    app.click(key, "Clicks");
    app.draw(key);
    app.inputs(panel);
    let _ = app.input(
        key,
        &key_with(NamedKey::Escape, Modifiers::NONE, KeyState::Released),
    );
    let _ = app.input(key, &char_with("a", Modifiers::NONE, KeyState::Pressed));
    assert!(plain_active(&app, key));
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    assert!(plain_active(&app, key));
    assert!(app.inputs(panel) >= 1);

    assert!(app.windows.open_shells_menu(&mut app.host, key));
    app.draw(key);
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    let shift_tab = key_with(NamedKey::Tab, Modifiers::SHIFT, KeyState::Pressed);
    assert!(app.input(key, &shift_tab).redraw);
    assert!(
        !app.input(key, &char_with("x", Modifiers::NONE, KeyState::Pressed))
            .redraw
    );
    app.inputs(panel);
    let enter_ret = app.input(key, &key_press(Key::Named(NamedKey::Enter)));
    assert!(enter_ret.used && enter_ret.redraw && !plain_active(&app, key));
    assert_eq!(app.inputs(panel), 0, "Return Enter must not leak to panel");

    assert!(app.windows.open_shells_menu(&mut app.host, key));
    app.draw(key);
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    assert_eq!(app.windows.window(key).unwrap().panel_focus(), Some(panel));
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    assert!(!plain_active(&app, key));
}

#[test]
fn set_focused_follow_shell_and_sync_shell_state_keep_focus_drags_and_escape_clean() {
    let mut app = App::new("plain-focus-sync", true);
    load_shell_b(&mut app);
    let (w1, _, _) = app.two_charts();
    let (w2, _) = app.chart_window();
    let panel = app.panel(w1);
    app.draw(w1);
    app.draw(w2);

    let panel_num = u64::try_from(panel.index()).unwrap();
    app.windows
        .set_keyboard_target(&mut app.host, w1, KeyboardTarget::Panel(panel_num))
        .unwrap();
    drop(app.host.take_shell_inputs());
    app.inputs(panel);
    assert!(app.windows.set_focused(&mut app.host, w1, false));
    assert!(app.inputs(panel) >= 1 && app.host.take_shell_inputs().is_empty());
    assert!(app.windows.set_focused(&mut app.host, w1, true));

    app.draw(w1);
    app.draw(w2);
    assert!(!app.windows.follow_shell(&app.host));
    assert!(app.windows.open_shells_menu(&mut app.host, w1));
    assert_eq!(app.windows.window(w1).unwrap().panel_focus(), None);
    app.draw(w1);
    assert!(app.windows.follow_shell(&app.host));
    assert!(plain_active(&app, w1));

    let _ = app.input(w1, &key_press(Key::Named(NamedKey::Escape)));
    let _ = app.input(w1, &key_press(Key::Named(NamedKey::Escape)));
    app.windows
        .set_keyboard_target(&mut app.host, w1, KeyboardTarget::Shell)
        .unwrap();
    assert!(app.windows.open_shells_menu(&mut app.host, w1));
    app.draw(w1);
    drop(app.host.take_shell_inputs());
    let _ = app.windows.set_focused(&mut app.host, w1, false);
    assert!(app.host.take_shell_inputs().is_empty());
    let _ = app.windows.set_focused(&mut app.host, w1, true);

    let theme = app.theme.clone();
    let commands = Commands::default();
    let keymap = Keymap::default();
    let ctx = ShellContext::new(&theme, &commands, &keymap, &[]);
    app.host
        .swap_shell(&ShellChoice::Plugin(SHELL_B.to_owned()), &ctx)
        .unwrap();
    assert_eq!(app.windows.plain_bar_mode(&app.host), None);
    app.windows.close_panel(&mut app.host, w1, panel).unwrap();
    app.draw(w1);
    let _ = app.input(w1, &press(400.0, 200.0));
    assert!(app.windows.window(w1).unwrap().divider_drag.is_some());
    app.host
        .swap_shell(&ShellChoice::Plugin(SHELL.to_owned()), &ctx)
        .unwrap();
    assert!(app.windows.follow_shell(&app.host));
    assert!(app.windows.window(w1).unwrap().divider_drag.is_none());
}

const LONG_SHELL: &str = "com.acme.workstation.shell";

fn long_shell_wasm() -> Vec<u8> {
    const LONG_MANIFEST: StaticManifest = StaticManifest {
        id: LONG_SHELL,
        version: "0.1.0",
        roles: &[Role::Shell],
        permissions: &[],
        ..StaticManifest::BLANK
    };
    let manifest_bytes = LONG_MANIFEST
        .encode::<{ LONG_MANIFEST.encoded_len() }>()
        .unwrap();
    with_section(
        &wasm("achart-test-plugin-shell"),
        achart_abi::manifest::SECTION,
        &manifest_bytes,
    )
    .unwrap()
}

fn draw_at(app: &mut App, key: crate::WindowKey, size: LogicalSize<u32>) -> Vec<Command> {
    app.windows
        .draw_window(&mut app.host, key, size, &app.theme)
        .unwrap()
}

fn input_at(
    app: &mut App,
    key: crate::WindowKey,
    size: LogicalSize<u32>,
    event: &Input,
) -> crate::Routed {
    app.windows.input(&mut app.host, key, event, size).unwrap()
}

fn find_label(commands: &[Command], needle: &str) -> Point {
    labels(commands)
        .into_iter()
        .find_map(|(text, pt)| (text == needle).then_some(pt))
        .unwrap_or_else(|| panic!("no {needle:?} in {:?}", texts(commands)))
}

#[test]
fn plain_bar_and_popover_clips_match_screen_coordinates_under_title_bar() {
    let mut app = App::new("plain-clip-coords", true);
    let (key, _) = app.chart_window();
    app.windows
        .set_title_bar(key, Some(rect(0.0, 0.0, 800.0, 30.0)))
        .unwrap();
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    let drawn = app.draw(key);
    let bar = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .bar_rect();
    assert_eq!(bar.y.to_bits(), 30.0_f32.to_bits());
    // Last two commands are bar clip and popover clip.
    let (bar_off, bar_clip, _) = clip(&drawn[drawn.len() - 2]);
    assert_eq!(bar_off, Point::new(0.0, 30.0));
    assert_eq!(bar_clip, rect(0.0, 0.0, bar.width, bar.height));
    let (pop_off, pop_clip, _) = clip(&drawn[drawn.len() - 1]);
    assert!(pop_off.x > 0.0 && pop_off.y > 30.0, "{pop_off:?}");
    assert_eq!(
        rect(
            pop_off.x + pop_clip.x,
            pop_off.y + pop_clip.y,
            pop_clip.width,
            pop_clip.height,
        ),
        rect(0.0, 0.0, 800.0, 400.0),
        "popover clip lands on whole window in screen coords"
    );
}

fn click_point_at(app: &mut App, key: crate::WindowKey, size: LogicalSize<u32>, pt: Point) {
    let _ = input_at(app, key, size, &press(pt.x, pt.y));
    let _ = input_at(app, key, size, &release(pt.x, pt.y));
}

fn assert_labels_in_bar(drawn: &[Command], bar: achart_draw::Rect, needles: &[&str]) {
    for &needle in needles {
        let pt = find_label(drawn, needle);
        assert!(
            pt.x >= 0.0 && pt.x <= bar.width && pt.y >= bar.y && pt.y <= bar.y + bar.height,
            "{needle} at {pt:?} must sit inside bar {bar:?}"
        );
    }
}

#[test]
fn narrow_failed_shell_bar_keeps_recovery_controls_inside_bar_and_clickable() {
    let mut app = App::new("plain-narrow-failed", false);
    app.host.load_plugin(&long_shell_wasm(), &[]).unwrap();
    let (key, _) = app.chart_window();
    let theme = app.theme.clone();
    app.host
        .start_shell(LONG_SHELL, Some(vec![1, 2, 3]), &theme, None)
        .unwrap();
    assert!(app.host.shell_failure().is_some());

    let narrow = LogicalSize::new(480, 360);
    let drawn = draw_at(&mut app, key, narrow);
    let bar = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .bar_rect();
    assert!(bar.width <= 480.0 && bar.y + bar.height < 360.0, "{bar:?}");
    assert_labels_in_bar(&drawn, bar, &["Restart", "Reset layout", LONG_SHELL]);

    // Shells trigger opens popover within [0, 480], and Reset layout recovers cleanly.
    click_point_at(&mut app, key, narrow, find_label(&drawn, LONG_SHELL));
    assert!(app.windows.shells_menu_open(key));
    let pop = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .popover_rect()
        .unwrap();
    assert!(pop.x >= 0.0 && pop.x + pop.width <= 480.0, "{pop:?}");
    let _ = input_at(
        &mut app,
        key,
        narrow,
        &key_press(Key::Named(NamedKey::Escape)),
    );
    click_point_at(&mut app, key, narrow, find_label(&drawn, "Reset layout"));
    assert_eq!(app.host.shell_failure(), None);

    // Ultra-narrow window truncates long dropdown labels instead of overflowing bar width.
    app.host
        .start_shell(LONG_SHELL, Some(vec![1, 2, 3]), &theme, None)
        .unwrap();
    let tiny = LogicalSize::new(280, 360);
    let tiny_drawn = draw_at(&mut app, key, tiny);
    let tiny_bar = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .bar_rect();
    assert_labels_in_bar(&tiny_drawn, tiny_bar, &["Restart", "Reset layout"]);
}

#[test]
fn many_panels_keep_controls_visible_and_tabs_dropdown_switches_panels() {
    let mut app = App::new("plain-many-panels", true);
    let (key, _) = app.chart_window();
    let panels: Vec<_> = (0..15).map(|_| app.panel(key)).collect();
    let size = LogicalSize::new(800, 600);

    // Escape mode with 15 panels: tabs switch to dropdown, Return & Shells stay in [0, 800].
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    let _ = input_at(
        &mut app,
        key,
        size,
        &key_press(Key::Named(NamedKey::Escape)),
    );
    let drawn = draw_at(&mut app, key, size);
    let bar = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .bar_rect();
    assert_labels_in_bar(&drawn, bar, &["Charts", "Return", SHELL]);

    // Overflowing Window tabs dropdown does NOT report `shells_menu_open` and keeps escape open.
    click_point_at(&mut app, key, size, find_label(&drawn, "Charts"));
    assert!(!app.windows.shells_menu_open(key));
    let pop_drawn = draw_at(&mut app, key, size);
    click_point_at(&mut app, key, size, popover_label(&pop_drawn, "test.panel"));
    assert!(plain_active(&app, key));
    assert!(panels.contains(&app.windows.window(key).unwrap().panel_focus().unwrap()));

    // Shells popover fits inside [0, 800] and Return exits escape mode.
    click_point_at(&mut app, key, size, popover_label(&drawn, SHELL));
    assert!(app.windows.shells_menu_open(key));
    let pop = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .popover_rect()
        .unwrap();
    assert!(pop.x >= 0.0 && pop.x + pop.width <= 800.0, "{pop:?}");
    let _ = input_at(
        &mut app,
        key,
        size,
        &key_press(Key::Named(NamedKey::Escape)),
    );
    click_point_at(&mut app, key, size, find_label(&drawn, "Return"));
    assert!(!plain_active(&app, key));

    // Failed shell with 15 panels keeps Restart and Reset layout inside [0, 800] and clickable.
    assert!(app.host.shell_command(WindowId(key.0), "break"));
    let failed = draw_at(&mut app, key, size);
    let failed_bar = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .bar_rect();
    assert_labels_in_bar(&failed, failed_bar, &["Restart", "Reset layout"]);
    click_point_at(&mut app, key, size, find_label(&failed, "Restart"));
    assert_eq!(app.host.shell_failure(), None);
}

#[test]
fn plain_bar_dropdown_and_focus_block_panel_text_and_text_area() {
    let mut app = App::new("plain-block-text", true);
    let form_wasm = wasm("achart-test-plugin-form");
    app.host.load_plugin(&form_wasm, &[]).unwrap();
    let (key, _) = app.chart_window();
    let form = app
        .windows
        .open_panel(&mut app.host, key, "test.form", form_settings())
        .unwrap();
    app.host.stop_shell();
    app.draw(key);
    app.click(key, "test.form");
    let drawn = app.draw(key);
    // Focus the Name text field inside `test.form` (label "Name" is to the left of the field).
    let name_lbl = find_label(&drawn, "Name");
    let _ = app.input(key, &press(name_lbl.x + 120.0, name_lbl.y));
    let _ = app.input(key, &release(name_lbl.x + 120.0, name_lbl.y));
    app.draw(key);
    assert!(
        app.windows.text_area(&app.host, key).is_some(),
        "focused form field reports text_area"
    );

    // 1. Queued `open_shells_menu` (`Dropdown::WantOpen`, before `ui` has focus) blocks `text_area`
    // and consumes `Windows::text` without leaking to `form`.
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    assert!(app.windows.shells_menu_open(key));
    assert_eq!(app.windows.text_area(&app.host, key), None);
    app.inputs(form);
    let queued = app
        .windows
        .text(&mut app.host, key, TextEvent::Commit("NOPE".into()));
    assert!(queued.used && !queued.redraw && app.inputs(form) == 0);

    // 2. Open dropdown after draw and closing via Escape (bar still focused) keep blocking text.
    app.draw(key);
    assert_eq!(app.windows.text_area(&app.host, key), None);
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    assert!(!app.windows.shells_menu_open(key));
    assert_eq!(app.windows.text_area(&app.host, key), None);
    let focused = app
        .windows
        .text(&mut app.host, key, TextEvent::Commit("STILL_NOPE".into()));
    assert!(focused.used && !focused.redraw && app.inputs(form) == 0);

    // Clicking back inside the form field restores `text_area` and text delivery.
    let _ = app.input(key, &press(name_lbl.x + 120.0, name_lbl.y));
    let _ = app.input(key, &release(name_lbl.x + 120.0, name_lbl.y));
    assert!(app.windows.text_area(&app.host, key).is_some());
    let delivered = app
        .windows
        .text(&mut app.host, key, TextEvent::Commit("OK".into()));
    assert!(delivered.used && app.inputs(form) >= 1);
}

fn is_captured(app: &App, key: crate::WindowKey) -> bool {
    app.windows
        .window(key)
        .unwrap()
        .panel_state
        .captured
        .is_some()
}

#[test]
fn host_chrome_preserves_pointer_captures_and_commits_divider_drags() {
    let mut app = App::new("plain-captures-drags", true);
    let (key, _, _) = app.two_charts();
    let _panel = app.panel(key);
    app.windows
        .set_title_bar(key, Some(rect(100.0, 0.0, 400.0, 30.0)))
        .unwrap();
    app.draw(key);

    // 1. Title-bar `Shells` passes Moves/Releases during shell capture, but Primary press breaks in.
    let btn = app.windows.title_bar_shells_rect(key).unwrap();
    let btn_pt = Point::new(btn.x + btn.width * 0.5, btn.y + btn.height * 0.5);
    let tab = app.label(key, "All");
    let _ = app.input(key, &press(tab.x, tab.y));
    assert!(is_captured(&app, key));
    let _ = app.input(key, &moved(btn_pt.x, btn_pt.y));
    assert_ne!(app.windows.cursor(key), Cursor::Hand);
    let _ = app.input(key, &release(btn_pt.x, btn_pt.y));
    assert!(!is_captured(&app, key));
    let _ = app.input(key, &press(tab.x, tab.y));
    let break_in = app.input(key, &press(btn_pt.x, btn_pt.y));
    assert!(break_in.used && break_in.redraw && app.windows.shells_menu_open(key));

    // 2. Chart and panel captures released over the closed plain host bar finish cleanly.
    app.host.stop_shell();
    app.draw(key);
    let bar = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .bar_rect();
    let _ = app.input(key, &press(100.0, bar.y + bar.height + 50.0));
    assert!(is_captured(&app, key));
    let _ = app.input(key, &moved(200.0, bar.y + 5.0));
    let _ = app.input(key, &release(200.0, bar.y + 5.0));
    assert!(!is_captured(&app, key));
    app.click(key, "Clicks");
    app.draw(key);
    let _ = app.input(key, &press(100.0, bar.y + bar.height + 50.0));
    assert!(is_captured(&app, key));
    let _ = app.input(key, &release(200.0, bar.y + 5.0));
    assert!(!is_captured(&app, key));
    app.click(key, "Charts");
    app.draw(key);

    // 3. `open_shells_menu` while already plain commits in-flight divider drag into undo history.
    let before = app.windows.window(key).unwrap().layout().cloned();
    let div_y = bar.y + bar.height + 80.0;
    let _ = app.input(key, &press(400.0, div_y));
    let _ = app.input(key, &moved(280.0, div_y));
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    assert!(app.windows.window(key).unwrap().divider_drag.is_none());
    let achart_core::Walked::Step { app_edits, .. } = app.host.undo().unwrap() else {
        panic!("expected committed divider edit step");
    };
    app.windows.walked(app.host.graph(), &app_edits, |_, _, _| {
        achart_chart::ChartView::new()
    });
    assert_eq!(app.windows.window(key).unwrap().layout(), before.as_ref());
}

#[test]
fn open_dropdown_bar_button_click_and_sync_shell_divider_commit() {
    let mut app = App::new("plain-open-btn-commit", true);
    load_shell_b(&mut app);
    let (key, _, _) = app.two_charts();
    app.draw(key);

    // 1. Clicking Return while Shells dropdown is open: press + drag outside + release cancels
    // cleanly without leaking release or leaving button stuck; press + release on Return exits.
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    let drawn = app.draw(key);
    let ret = find_label(&drawn, "Return");
    let _ = app.input(key, &press(ret.x, ret.y));
    assert!(!app.windows.shells_menu_open(key));
    let _ = app.input(key, &moved(100.0, 350.0));
    let rel_out = app.input(key, &release(100.0, 350.0));
    assert!(rel_out.used && plain_active(&app, key));

    assert!(app.windows.open_shells_menu(&mut app.host, key));
    app.draw(key);
    let _ = app.input(key, &press(ret.x, ret.y));
    let _ = app.input(key, &release(ret.x, ret.y));
    assert!(!plain_active(&app, key), "click on Return while open exits");

    // 2. `sync_shell_state` commits an in-flight divider drag on shell swap into undo history.
    app.draw(key);
    let before = app.windows.window(key).unwrap().layout().cloned();
    let _ = app.input(key, &press(400.0, 200.0));
    let _ = app.input(key, &moved(280.0, 200.0));
    assert!(app.windows.window(key).unwrap().divider_drag.is_some());
    let commands = Commands::default();
    let keymap = Keymap::default();
    let ctx = ShellContext::new(&app.theme, &commands, &keymap, &[]);
    app.host
        .swap_shell(&ShellChoice::Plugin(SHELL_B.to_owned()), &ctx)
        .unwrap();
    app.draw(key);
    assert!(app.windows.window(key).unwrap().divider_drag.is_none());
    let achart_core::Walked::Step { app_edits, .. } = app.host.undo().unwrap() else {
        panic!("expected sync_shell_state to commit divider drag");
    };
    app.windows.walked(app.host.graph(), &app_edits, |_, _, _| {
        achart_chart::ChartView::new()
    });
    assert_eq!(app.windows.window(key).unwrap().layout(), before.as_ref());
}

#[test]
fn bar_clicks_after_dropdown_close_and_no_redraw_keys_behave_cleanly() {
    let mut app = App::new("plain-post-close-keys", true);
    let (key, _, _) = app.two_charts();
    let panel = app.panel(key);
    app.draw(key);

    // 1. Secondary-click outside resets Hand cursor & closes dropdown; immediate click on Return
    // works WITHOUT an intervening draw.
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    let drawn = app.draw(key);
    let ret = find_label(&drawn, "Return");
    let opt = popover_label(&drawn, SHELL);
    let _ = app.input(key, &moved(opt.x, opt.y));
    assert_eq!(app.windows.cursor(key), Cursor::Hand);
    let _ = app.input(key, &secondary(100.0, 350.0));
    assert!(!app.windows.shells_menu_open(key));
    assert_eq!(app.windows.cursor(key), Cursor::Arrow);
    let _ = app.input(key, &press(ret.x, ret.y));
    let _ = app.input(key, &release(ret.x, ret.y));
    assert!(!plain_active(&app, key), "Return worked without draw");

    // 2. Focus loss/regain closes dropdown; immediate click on Return still works without draw.
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    app.draw(key);
    let _ = app.windows.set_focused(&mut app.host, key, false);
    let _ = app.windows.set_focused(&mut app.host, key, true);
    let _ = app.input(key, &press(ret.x, ret.y));
    let _ = app.input(key, &release(ret.x, ret.y));
    assert!(!plain_active(&app, key));

    // 3. Consumed no-redraw bar keys (`ArrowLeft` on tab 0, repeated `Enter` on bar button)
    // return `used: true, redraw: false` and never leak to panels or charts.
    assert!(app.windows.open_shells_menu(&mut app.host, key));
    app.draw(key);
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Escape)));
    // From Shells, Tab passes Plugins and wraps to the tabs.
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Tab)));
    let _ = app.input(key, &key_press(Key::Named(NamedKey::Tab)));
    let left_zero = app.input(key, &key_press(Key::Named(NamedKey::ArrowLeft)));
    assert!(left_zero.used && !left_zero.redraw);
    let shift_tab = key_with(NamedKey::Tab, Modifiers::SHIFT, KeyState::Pressed);
    for _ in 0..3 {
        let _ = app.input(key, &shift_tab);
    }
    app.inputs(panel);
    let repeat_enter = key_with(NamedKey::Enter, Modifiers::NONE, KeyState::Repeated);
    let rep = app.input(key, &repeat_enter);
    assert!(rep.used && !rep.redraw && plain_active(&app, key));
    assert_eq!(app.inputs(panel), 0);
}

#[test]
fn title_bar_shells_and_hidden_marks_never_overlap_and_edge_cases_stay_clean() {
    let mut app = App::new("plain-edge-cases", true);
    load_shell_b(&mut app);
    let (w1, _) = app.chart_window();
    let (w2, _) = app.chart_window();
    let _panel = app.panel(w1);
    app.windows
        .set_title_bar(w1, Some(rect(0.0, 0.0, 800.0, 30.0)))
        .unwrap();
    assert!(app.windows.shell_command(&mut app.host, w1, "hide-panels"));
    app.draw(w1);

    // 1. Full-width title bar: `Shells` and hidden privileged mark are strictly disjoint & clickable.
    let shells_btn = app.windows.title_bar_shells_rect(w1).unwrap();
    let mark = app
        .windows
        .window(w1)
        .unwrap()
        .panel_state
        .hidden_marks
        .marks()[0]
        .1;
    assert!(mark.x + mark.width <= shells_btn.x || shells_btn.x + shells_btn.width <= mark.x);
    let _ = app.input(
        w1,
        &press(mark.x + mark.width * 0.5, mark.y + mark.height * 0.5),
    );
    assert!(app.windows.hidden_panels_open(w1) && !app.windows.shells_menu_open(w1));

    // 2. Direct Shell A -> Shell B swap clears stale hidden marks immediately.
    let (commands, keymap) = (Commands::default(), Keymap::default());
    let ctx = ShellContext::new(&app.theme, &commands, &keymap, &[]);
    app.host
        .swap_shell(&ShellChoice::Plugin(SHELL_B.to_owned()), &ctx)
        .unwrap();
    assert!(app.windows.follow_shell(&app.host) && !app.windows.hidden_panels_open(w1));
    assert!(
        app.windows
            .window(w1)
            .unwrap()
            .panel_state
            .hidden_marks
            .marks()
            .is_empty()
    );

    // 3. `set_title_bar` keeps rect when unchanged and clears it immediately when changed.
    app.draw(w1);
    app.windows
        .set_title_bar(w1, Some(rect(0.0, 0.0, 800.0, 30.0)))
        .unwrap();
    assert!(app.windows.title_bar_shells_rect(w1).is_some());
    app.windows
        .set_title_bar(w1, Some(rect(100.0, 0.0, 400.0, 30.0)))
        .unwrap();
    assert_eq!(app.windows.title_bar_shells_rect(w1), None);

    // 4. SelectShell closes dropdowns across ALL windows.
    assert!(app.windows.open_shells_menu(&mut app.host, w1));
    assert!(app.windows.open_shells_menu(&mut app.host, w2));
    let drawn1 = app.draw(w1);
    app.draw(w2);
    let pick_none = popover_label(&drawn1, "None");
    let _ = app.input(w1, &press(pick_none.x, pick_none.y));
    assert!(!app.windows.shells_menu_open(w1) && !app.windows.shells_menu_open(w2));
}

#[test]
fn hover_leave_redraw_for_shell_and_panel_and_multiwindow_failed_restart_close() {
    // 1. Moving from hovered shell tab onto title-bar `Shells` propagates shell's leave redraw.
    let mut app = App::new("plain-leave-redraw", true);
    app.host
        .load_plugin(&wasm("achart-test-plugin-form"), &[])
        .unwrap();
    let (key, _) = app.chart_window();
    let _form = app
        .windows
        .open_panel(&mut app.host, key, "test.form", form_settings())
        .unwrap();
    app.windows
        .set_title_bar(key, Some(rect(100.0, 0.0, 400.0, 30.0)))
        .unwrap();
    app.draw(key);
    let tab = app.label(key, "All");
    let _ = app.input(key, &moved(tab.x, tab.y));
    drop(app.host.take_shell_inputs());
    let btn = app.windows.title_bar_shells_rect(key).unwrap();
    let btn_pt = Point::new(btn.x + btn.width * 0.5, btn.y + btn.height * 0.5);
    let into_shells = app.input(key, &moved(btn_pt.x, btn_pt.y));
    assert!(into_shells.used && into_shells.redraw && app.host.take_shell_inputs().len() == 1);
    let stay_shells = app.input(key, &moved(btn_pt.x, btn_pt.y));
    assert!(stay_shells.used && !stay_shells.redraw && app.host.take_shell_inputs().is_empty());

    // 2. Moving from hovered chart or panel onto empty bar space propagates leave redraw, and
    // hovering the bar without pressing does not capture the pointer when moving back out.
    app.host.stop_shell();
    app.draw(key);
    let bar = app
        .windows
        .window(key)
        .unwrap()
        .panel_state
        .plain
        .bar_rect();
    let _ = app.input(key, &moved(450.0, bar.y + bar.height + 50.0));
    let leave_chart = app.input(key, &moved(450.0, bar.y + bar.height * 0.5));
    assert!(leave_chart.redraw && app.windows.window(key).unwrap().hovered.is_none());
    let _ = app.input(key, &moved(450.0, bar.y + bar.height + 50.0));
    assert!(app.windows.window(key).unwrap().hovered.is_some());
    app.click(key, "Form");
    let drawn = app.draw(key);
    let apply = find_label(&drawn, "Apply");
    let _ = app.input(key, &moved(apply.x, apply.y));
    let into_bar = app.input(key, &moved(450.0, bar.y + bar.height * 0.5));
    assert!(into_bar.used && into_bar.redraw);

    // 3. Failed Restart (same failed shell, both windows stay plain) still closes dropdown in w2.
    let mut bad = App::new("plain-close-all-failed", false);
    let (w1, _) = bad.chart_window();
    let (w2, _) = bad.chart_window();
    let theme = bad.theme.clone();
    bad.host
        .start_shell(SHELL, Some(vec![1, 2, 3]), &theme, None)
        .unwrap();
    bad.draw(w1);
    bad.draw(w2);
    assert!(bad.windows.open_shells_menu(&mut bad.host, w2));
    bad.draw(w2);
    assert!(bad.windows.shells_menu_open(w2));
    bad.click(w1, "Restart");
    assert!(!bad.windows.shells_menu_open(w2));
}
