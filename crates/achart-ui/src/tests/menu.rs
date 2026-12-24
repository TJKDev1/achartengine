use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::input::{
    Button as MouseButton, Input, Key as KeyName, KeyEvent, KeyState, Modifiers, NamedKey,
    PointerAction, TextEvent, TouchPhase,
};
use achart_draw::semantic::{Node, Role};
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Paint, Point, Rect};

use super::{filled, flat, outlined, rect, shadow_pieces, texts};
use crate::testing::{
    Message, Panel, commit, fixed, key, key_with, moved, pointer, press, release, right_press,
    rows, touch, wheel,
};
use crate::widget::{ButtonKind, Handler, List, Menu, MenuItem, MenuTrigger};
use crate::{Cursor, Key, Widget};

const MENU_BTN: Key = Key(70);
const CTX_MENU: Key = Key(71);
const INNER_CTX: Key = Key(72);
const UNDER_BTN: Key = Key(73);
const FIELD: Key = Key(74);
const LIST: Key = Key(75);
const SECOND_BTN: Key = Key(76);
const DROPDOWN: Key = Key(77);

fn sample_items() -> Vec<MenuItem<'static, Message>> {
    vec![
        MenuItem::disabled("Disabled top"),
        MenuItem::separator(),
        MenuItem::with_shortcut("Copy", "Ctrl+C", Message::Pressed(1)),
        MenuItem::disabled("Paste"),
        MenuItem::separator(),
        MenuItem::action("Delete", Message::Pressed(2)),
    ]
}

fn find_node(node: &Node, id: Key) -> Option<&Node> {
    if node.id == id.0 {
        return Some(node);
    }
    node.children.iter().find_map(|child| find_node(child, id))
}

fn paints(commands: &[Command]) -> Vec<Paint> {
    flat(commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::FillRects { color, .. }
            | Command::FillTriangles { color, .. }
            | Command::Text { color, .. }
            | Command::Shadow { color, .. } => Some(*color),
            Command::Segments { stroke, .. }
            | Command::Polyline { stroke, .. }
            | Command::StrokeRects { stroke, .. } => Some(stroke.color),
            Command::Clip { .. } => None,
        })
        .collect()
}

fn popover_rect<S: 'static>(panel: &mut Panel<S>) -> Option<Rect> {
    panel.view().popover.map(|p| p.rect)
}

#[test]
fn a_press_on_the_space_around_a_menus_rows_does_nothing() {
    let mut panel = fixed(|| Widget::menu_button(MENU_BTN, "Actions", sample_items()));
    panel.input(&press(10.0, 10.0));
    let pop = panel.view().popover.expect("menu popover open");
    // The list is 106 tall from y 26, and its rows lie 4 inside it.
    // The space around the rows, at the top, the bottom, the left and the right.
    let right = pop.rect.width - 2.0;
    for (x, y) in [(15.0, 28.0), (15.0, 130.0), (2.0, 66.0), (right, 66.0)] {
        let around = panel.input(&press(x, y));
        assert!(around.used && around.messages.is_empty(), "({x}, {y})");
        assert_eq!(panel.input(&moved(x, y)).cursor, Cursor::Arrow);
        let secondary = panel.input(&right_press(x, y));
        assert!(secondary.used, "({x}, {y})");
        let pop = panel.view().popover.expect("stays open around the rows");
        assert_eq!(filled(&pop.commands, ColorToken::Hover), [], "({x}, {y})");
    }
    let below = panel.input(&press(15.0, 133.0));
    assert!(below.messages.is_empty());
    assert_eq!(popover_rect(&mut panel), None, "a press outside closes it");
}

#[test]
fn a_menus_shadow_leaves_out_its_button_and_the_gap_is_on_neither() {
    let mut panel = fixed(|| Widget::menu_button(MENU_BTN, "Actions", sample_items()));
    panel.input(&press(10.0, 10.0));
    let button = find_node(&panel.tree(), MENU_BTN).expect("button").rect;
    let pieces = shadow_pieces(&panel.view().popover.expect("open").commands);
    assert!(!pieces.is_empty());
    for piece in pieces {
        let beside = piece.x + piece.width <= button.x
            || piece.x >= button.x + button.width
            || piece.y >= button.y + button.height
            || piece.y + piece.height <= button.y;
        assert!(beside, "{piece:?} is on the button, {button:?}");
    }
    // The button ends at 20 and the menu starts at 26.
    panel.input(&moved(10.0, 23.0));
    assert!(popover_rect(&mut panel).is_some(), "crossing the gap");
    let pressed = panel.input(&press(10.0, 23.0));
    assert!(pressed.used && pressed.messages.is_empty());
    assert_eq!(popover_rect(&mut panel), None, "a press there closes it");

    let mut context =
        fixed(|| Widget::context_menu(CTX_MENU, "Ctx", Widget::text("Area"), sample_items()));
    context.input(&right_press(5.0, 5.0));
    let commands = context.view().popover.expect("open").commands;
    let shadows = flat(&commands)
        .into_iter()
        .filter(|command| matches!(command, Command::Shadow { .. }))
        .count();
    assert_eq!(shadows, 1);
    assert!(matches!(commands[0], Command::Shadow { .. }), "in no clip");
}

#[test]
fn menu_button_opens_step2_popover_renders_items_and_activates_on_click() {
    let mut panel = fixed(|| {
        Widget::column(vec![
            Widget::menu_button(MENU_BTN, "Actions", sample_items()),
            Widget::button(UNDER_BTN, "Underneath", Message::Pressed(99)),
        ])
    });
    // Button is at y=0..20. Hover shows Hand.
    assert_eq!(panel.input(&moved(10.0, 10.0)).cursor, Cursor::Hand);
    let opened = panel.input(&press(10.0, 10.0));
    assert!(opened.used && opened.redraw);
    assert_eq!(panel.ui.focus(), Some(MENU_BTN));

    let frame = panel.view();
    let pop = frame.popover.expect("menu popover open");
    // 4 action rows (80px) + 2 separators (2 * (8 + 1) = 18px) + 4px around = 106px tall, 6
    // below the button, which ends at y=20.
    assert_eq!((pop.rect.y, pop.rect.height), (26.0, 106.0));
    let shadow = flat(&pop.commands)
        .into_iter()
        .find(|command| matches!(command, Command::Shadow { .. }));
    assert!(matches!(shadow, Some(Command::Shadow { rect, .. }) if *rect == pop.rect));
    let pop_texts = texts(&pop.commands);
    assert!(pop_texts.contains(&String::from("Copy")));
    assert!(pop_texts.contains(&String::from("Ctrl+C")));
    assert!(pop_texts.contains(&String::from("Delete")));
    for paint in paints(&frame.commands)
        .into_iter()
        .chain(paints(&pop.commands))
    {
        assert!(
            matches!(paint, Paint::Token(_) | Paint::Surface(_)),
            "non-theme paint: {paint:?}"
        );
    }

    // Clicking disabled item (y=35) or separator (y=52) consumes input without closing.
    let dis = panel.input(&press(15.0, 35.0));
    assert!(dis.used && dis.messages.is_empty());
    assert!(popover_rect(&mut panel).is_some(), "stays open on disabled");
    let sep = panel.input(&press(15.0, 52.0));
    assert!(sep.used && sep.messages.is_empty());
    assert!(
        popover_rect(&mut panel).is_some(),
        "stays open on separator"
    );

    // Hovering enabled item "Delete" (y = 30 + 20 + 9 + 20 + 20 + 9 = 108..128) highlights it.
    let hov_dis = panel.input(&moved(15.0, 35.0));
    assert_eq!(hov_dis.cursor, Cursor::Arrow);
    let hov_del = panel.input(&moved(15.0, 111.0));
    assert_eq!(hov_del.cursor, Cursor::Hand);
    let pop = panel.view().popover.expect("open");
    assert_eq!(
        filled(&pop.commands, ColorToken::Hover),
        [rect(4.0, 108.0, pop.rect.width - 8.0, 20.0)]
    );

    // Clicking "Delete" activates it, closes menu, and keeps focus on the button.
    let picked = panel.input(&press(15.0, 111.0));
    assert_eq!(picked.messages, [Message::Pressed(2)]);
    assert_eq!(popover_rect(&mut panel), None);
    assert_eq!(panel.ui.focus(), Some(MENU_BTN));
}

#[test]
fn menu_keyboard_navigation_skips_disabled_and_separators_and_restores_focus() {
    let mut panel = fixed(|| {
        Widget::column(vec![
            Widget::menu_button(MENU_BTN, "Menu", sample_items()),
            Widget::button(SECOND_BTN, "Next", Message::Pressed(50)),
        ])
    });
    panel.ui.set_focus(Some(MENU_BTN));
    // Open with Enter; first enabled item is index 2 ("Copy").
    let open = panel.input(&key(NamedKey::Enter));
    assert!(open.used && open.redraw && open.messages.is_empty());
    assert!(popover_rect(&mut panel).is_some());

    // ArrowUp stops at first enabled ("Copy"), ArrowDown jumps over disabled + separator to "Delete".
    panel.input(&key(NamedKey::ArrowUp));
    let moved_down = panel.input(&key(NamedKey::ArrowDown));
    assert!(moved_down.used && moved_down.redraw);
    // Repeated Enter is consumed without firing.
    let rep_enter = Input::Key(KeyEvent {
        key: KeyName::Named(NamedKey::Enter),
        unmodified: KeyName::Named(NamedKey::Enter),
        state: KeyState::Repeated,
        modifiers: Modifiers::NONE,
    });
    assert!(panel.input(&rep_enter).messages.is_empty());
    assert_eq!(panel.inputs(&[key(NamedKey::Space)]), [Message::Pressed(2)]);
    assert_eq!(popover_rect(&mut panel), None);
    assert_eq!(panel.ui.focus(), Some(MENU_BTN));

    // Reopen with ArrowDown, End activates last enabled ("Delete"), Home activates first ("Copy").
    assert_eq!(
        panel.inputs(&[
            key(NamedKey::ArrowDown),
            key(NamedKey::End),
            key(NamedKey::Enter),
        ]),
        [Message::Pressed(2)],
        "End selects last enabled item"
    );
    assert_eq!(
        panel.inputs(&[
            key(NamedKey::ArrowDown),
            key(NamedKey::End),
            key(NamedKey::Home),
            key(NamedKey::Enter),
        ]),
        [Message::Pressed(1)],
        "Home returns to first enabled item"
    );
    panel.inputs(&[key(NamedKey::ArrowDown), key(NamedKey::Escape)]);
    assert_eq!(popover_rect(&mut panel), None);
    assert_eq!(panel.ui.focus(), Some(MENU_BTN));

    // Reopen and press Tab: closes menu and advances focus to SECOND_BTN.
    panel.inputs(&[key(NamedKey::Space), key(NamedKey::Tab)]);
    assert_eq!(popover_rect(&mut panel), None);
    assert_eq!(panel.ui.focus(), Some(SECOND_BTN));
}

#[test]
fn context_menu_opens_on_secondary_click_supports_nesting_and_restores_prior_focus() {
    let mut panel = fixed(|| {
        Widget::column(vec![
            Widget::button(UNDER_BTN, "Focus Me", Message::Pressed(10)),
            Widget::context_menu(
                CTX_MENU,
                "Outer menu",
                Widget::column(vec![
                    Widget::text("Outer region"),
                    Widget::context_menu(
                        INNER_CTX,
                        "Inner menu",
                        Widget::text("Inner region"),
                        vec![MenuItem::action("Inner act", Message::Pressed(20))],
                    ),
                ]),
                vec![MenuItem::action("Outer act", Message::Pressed(30))],
            ),
        ])
    });
    // Focus UNDER_BTN first.
    panel.input(&key(NamedKey::Tab));
    assert_eq!(panel.ui.focus(), Some(UNDER_BTN));

    // Right-click on "Outer region" (y = 28..40) opens outer context menu at pointer.
    let opened = panel.input(&right_press(20.0, 32.0));
    assert!(opened.used && opened.redraw);
    assert_eq!(
        popover_rect(&mut panel).map(|r| (r.x, r.y)),
        Some((20.0, 32.0))
    );
    // Escape closes and restores focus to UNDER_BTN.
    panel.input(&key(NamedKey::Escape));
    assert_eq!(popover_rect(&mut panel), None);
    assert_eq!(panel.ui.focus(), Some(UNDER_BTN));

    // Right-click on "Inner region" (y = 48..60) opens innermost context menu.
    panel.input(&right_press(20.0, 52.0));
    let pop = panel.view().popover.expect("inner menu open");
    assert_eq!(texts(&pop.commands), [String::from("Inner act")]);
    assert_eq!(
        panel.inputs(&[key(NamedKey::Enter)]),
        [Message::Pressed(20)]
    );
    assert_eq!(panel.ui.focus(), Some(UNDER_BTN), "focus restored");

    // Right-click outside context menus does nothing.
    let outside = panel.input(&right_press(20.0, 5.0));
    assert!(!outside.used && popover_rect(&mut panel).is_none());
}

#[test]
fn outside_primary_secondary_touch_wheel_and_keys_dismiss_without_leaking() {
    let mut panel = Panel::new(
        String::from("abc"),
        |text| {
            Widget::column(vec![
                Widget::menu_button(MENU_BTN, "Actions", sample_items()),
                Widget::button(UNDER_BTN, "Danger", Message::Pressed(99)),
                Widget::text_field(FIELD, "Query", text.as_str(), Message::Typed),
                Widget::List(List {
                    key: LIST,
                    rows: rows("item ", 10),
                    selected: None,
                    shown: 3,
                    label: "List".into(),
                    on_select: Some(Handler::new(Message::Selected)),
                }),
            ])
        },
        |state, msg| {
            if let Message::Typed(next) = msg {
                *state = next;
            }
        },
    );
    // Open menu via button press.
    panel.input(&press(10.0, 10.0));
    assert!(popover_rect(&mut panel).is_some());

    // Wheel over list while menu is open is consumed without scrolling list.
    let wh = panel.input(&wheel(150.0, 100.0, -3.0));
    assert!(wh.used && !wh.redraw);
    assert!(panel.ui.state.scroll(LIST).total_cmp(&0.0).is_eq());

    // Moving pointer outside menu over UNDER_BTN clears highlight, does NOT hover UNDER_BTN.
    let mv = panel.input(&moved(150.0, 35.0));
    assert!(mv.used && mv.cursor == Cursor::Arrow);
    assert!(filled(&panel.view().commands, ColorToken::Hover).is_empty());

    // Primary press + release on UNDER_BTN dismisses menu and does NOT click UNDER_BTN.
    let dismiss = panel.inputs(&[press(150.0, 35.0), release(150.0, 35.0)]);
    assert!(dismiss.is_empty(), "button underneath did not fire");
    assert_eq!(popover_rect(&mut panel), None);

    // Secondary press outside open menu dismisses and does not leak.
    panel.input(&press(10.0, 10.0));
    let sec = panel.input(&right_press(200.0, 150.0));
    assert!(sec.used && sec.redraw && sec.messages.is_empty());
    assert_eq!(popover_rect(&mut panel), None);

    // Touch started outside open menu over overflowing List dismisses without tapping or scrolling.
    panel.input(&press(10.0, 10.0));
    let touched = panel.inputs(&[
        touch(TouchPhase::Started, 1, 200.0, 100.0),
        touch(TouchPhase::Moved, 1, 200.0, 60.0),
        touch(TouchPhase::Ended, 1, 200.0, 60.0),
    ]);
    assert!(touched.is_empty());
    assert_eq!(popover_rect(&mut panel), None);
    assert!(panel.ui.state.scroll(LIST).total_cmp(&0.0).is_eq());

    // Touch inside open menu activates the tapped item directly.
    panel.input(&press(10.0, 10.0));
    // "Copy" sits at y = 26 + 4 + 20 + 9 = 59..79.
    let tapped = panel.inputs(&[
        touch(TouchPhase::Started, 2, 15.0, 65.0),
        touch(TouchPhase::Ended, 2, 15.0, 65.0),
    ]);
    assert_eq!(tapped, [Message::Pressed(1)]);
}

#[test]
fn open_context_menu_blocks_typing_and_ime_into_focused_field_underneath() {
    let mut panel = Panel::new(
        String::from("hello"),
        |text| {
            Widget::context_menu(
                CTX_MENU,
                "Field menu",
                Widget::text_field(FIELD, "Input", text.as_str(), Message::Typed),
                vec![MenuItem::action("Clear", Message::Pressed(1))],
            )
        },
        |state, msg| {
            if let Message::Typed(next) = msg {
                *state = next;
            }
        },
    );
    panel.input(&key(NamedKey::Tab));
    assert_eq!(panel.ui.focus(), Some(FIELD));
    panel.input(&right_press(20.0, 10.0));
    assert!(popover_rect(&mut panel).is_some());
    assert_eq!(panel.view().text_area, None, "no IME area while menu open");

    // Backspace, Ctrl+Tab, Alt+Tab, Meta+Tab and IME commit never edit the field underneath.
    panel.inputs(&[
        key(NamedKey::Backspace),
        key_with(NamedKey::Tab, Modifiers::CONTROL),
        key_with(NamedKey::Tab, Modifiers::ALT),
        key_with(NamedKey::Tab, Modifiers::META),
    ]);
    panel.text(&commit("xyz"));
    assert!(
        popover_rect(&mut panel).is_some(),
        "modifier Tabs keep open"
    );
    assert_eq!(panel.state, "hello");

    // Escape closes menu and restores focus to FIELD so typing works again.
    panel.input(&key(NamedKey::Escape));
    assert_eq!(panel.ui.focus(), Some(FIELD));
    panel.text(&commit("!"));
    assert_eq!(panel.state, "!");
}

#[test]
fn menu_popover_clamps_inside_viewport_for_button_trigger() {
    let mut btn_panel = fixed(|| {
        Widget::column(vec![
            Widget::text("a"),
            Widget::text("b"),
            Widget::text("c"),
            Widget::row(vec![
                Widget::Fill,
                Widget::menu_button(
                    MENU_BTN,
                    "Go",
                    vec![
                        MenuItem::action("Very Long Menu Entry Name", Message::Pressed(1)),
                        MenuItem::action("Second Entry", Message::Pressed(2)),
                    ],
                ),
            ]),
        ])
    });
    btn_panel.area.width = 200.0;
    btn_panel.area.height = 85.0;
    let btn_rect = find_node(&btn_panel.tree(), MENU_BTN).expect("btn").rect;
    btn_panel.input(&press(btn_rect.x + 5.0, btn_rect.y + 5.0));
    let pop = popover_rect(&mut btn_panel).expect("button popover");
    assert!(
        pop.x >= 0.0 && pop.x + pop.width <= 200.0,
        "x clamped: {pop:?}"
    );
    assert!(
        pop.y >= 0.0 && pop.y + pop.height <= 85.0,
        "y flipped above: {pop:?}"
    );
}

#[test]
fn menu_popover_clamps_inside_viewport_for_context_trigger() {
    let mut ctx_panel = fixed(|| {
        Widget::context_menu(
            CTX_MENU,
            "Ctx",
            Widget::column(vec![
                Widget::text("row 1"),
                Widget::text("row 2"),
                Widget::text("row 3"),
                Widget::text("row 4"),
            ]),
            vec![
                MenuItem::action("Action One", Message::Pressed(1)),
                MenuItem::action("Action Two", Message::Pressed(2)),
            ],
        )
    });
    ctx_panel.area.width = 160.0;
    ctx_panel.area.height = 75.0;
    ctx_panel.input(&right_press(150.0, 65.0));
    let pop = popover_rect(&mut ctx_panel).expect("context popover");
    assert!(
        pop.x >= 0.0 && pop.x + pop.width <= 160.0,
        "x clamped: {pop:?}"
    );
    assert!(
        pop.y >= 0.0 && pop.y + pop.height <= 75.0,
        "y clamped: {pop:?}"
    );

    // Very small viewport clamps width to panel width and origin to (0, 0).
    ctx_panel.area.width = 40.0;
    ctx_panel.area.height = 25.0;
    let tiny = popover_rect(&mut ctx_panel).expect("tiny popover");
    assert_eq!((tiny.x, tiny.y, tiny.width), (0.0, 0.0, 40.0));
}

struct MenuState {
    present: bool,
    items_enabled: bool,
    empty: bool,
}

fn stateful_menu_panel() -> Panel<MenuState> {
    Panel::new(
        MenuState {
            present: true,
            items_enabled: true,
            empty: false,
        },
        |state| {
            let mut children = vec![Widget::button(UNDER_BTN, "Stay", Message::Pressed(1))];
            if state.present {
                let items = if state.empty {
                    Vec::new()
                } else if state.items_enabled {
                    sample_items()
                } else {
                    vec![MenuItem::disabled("Only disabled"), MenuItem::separator()]
                };
                children.push(Widget::Menu(Menu {
                    key: MENU_BTN,
                    label: "Tools".into(),
                    trigger: MenuTrigger::Button {
                        label: "Tools".into(),
                        kind: ButtonKind::Primary,
                    },
                    items,
                }));
            }
            Widget::column(children)
        },
        |_, _| {},
    )
}

#[test]
fn menu_semantic_tree_reports_expanded_menu_and_items_and_focus_loss_closes() {
    let mut panel = stateful_menu_panel();
    let closed_tree = panel.tree();
    let closed_btn = find_node(&closed_tree, MENU_BTN).expect("menu button");
    assert_eq!(closed_btn.role, Role::Button);
    assert!(!closed_btn.states.expanded && !closed_btn.states.disabled);

    panel.input(&press(10.0, 35.0));
    let tree = panel.tree();
    let open_btn = find_node(&tree, MENU_BTN).expect("open menu button");
    assert!(open_btn.states.expanded && open_btn.states.focused);
    let menu_node = open_btn.children.first().expect("semantic Role::Menu");
    assert_eq!(
        (menu_node.role, menu_node.name.as_str()),
        (Role::Menu, "Tools")
    );
    // 4 Action items (2 separators omitted from semantic tree) with exact rects.
    assert_eq!(menu_node.children.len(), 4);
    let item_rects: Vec<Rect> = menu_node.children.iter().map(|n| n.rect).collect();
    let w = menu_node.rect.width - 8.0;
    assert_eq!(
        item_rects,
        [
            rect(4.0, 58.0, w, 20.0),
            rect(4.0, 87.0, w, 20.0),
            rect(4.0, 107.0, w, 20.0),
            rect(4.0, 136.0, w, 20.0),
        ]
    );
    assert_eq!(
        (
            menu_node.children[1].role,
            menu_node.children[1].name.as_str(),
            menu_node.children[1].value.as_str(),
            menu_node.children[1].states.focused,
            menu_node.children[0].states.disabled,
        ),
        (Role::MenuItem, "Copy", "Ctrl+C", true, true)
    );

    // Panel losing focus hides popover; FocusLost closes open menu.
    panel.area.focused = false;
    assert_eq!(popover_rect(&mut panel), None);
    panel.area.focused = true;
    panel.text(&TextEvent::FocusLost);
    assert_eq!(popover_rect(&mut panel), None);
}

#[test]
fn menu_settle_cleans_up_disabled_empty_and_removed_menus() {
    let mut panel = stateful_menu_panel();
    // Open, then disable all items: settle clears highlight safely; keys do not fire.
    panel.input(&press(10.0, 35.0));
    panel.state.items_enabled = false;
    panel.view();
    assert!(panel.input(&key(NamedKey::ArrowDown)).used);
    assert!(panel.input(&key(NamedKey::Enter)).messages.is_empty());

    // Emptying items while open closes menu in settle; empty menu button is disabled.
    panel.state.empty = true;
    let empty_tree = panel.tree();
    assert_eq!(popover_rect(&mut panel), None);
    assert!(find_node(&empty_tree, MENU_BTN).is_some_and(|n| n.states.disabled));

    // Re-enable, reopen, then remove menu widget completely: settle clears open and focus cleanly.
    panel.state.empty = false;
    panel.state.items_enabled = true;
    panel.input(&press(10.0, 35.0));
    assert!(popover_rect(&mut panel).is_some());
    panel.state.present = false;
    assert_eq!(popover_rect(&mut panel), None);
    assert_eq!(panel.ui.focus(), None);
}

#[test]
fn menu_button_styles_and_zero_separator_height_edge_cases() {
    let mut panel = fixed(|| {
        Widget::column(vec![
            Widget::Menu(Menu {
                key: Key(80),
                label: "Quiet".into(),
                trigger: MenuTrigger::Button {
                    label: "Quiet".into(),
                    kind: ButtonKind::Quiet,
                },
                items: vec![MenuItem::action("A", Message::Pressed(1))],
            }),
            Widget::Menu(Menu {
                key: Key(81),
                label: "Destructive".into(),
                trigger: MenuTrigger::Button {
                    label: "Destructive".into(),
                    kind: ButtonKind::Destructive,
                },
                items: vec![MenuItem::action("B", Message::Pressed(2))],
            }),
            Widget::Menu(Menu {
                key: Key(82),
                label: "Empty".into(),
                trigger: MenuTrigger::Button {
                    label: "Empty".into(),
                    kind: ButtonKind::Secondary,
                },
                items: Vec::new(),
            }),
        ])
    });
    assert_eq!(
        panel.input(&moved(5.0, 60.0)).cursor,
        Cursor::Arrow,
        "empty"
    );
    let frame = panel.view();
    assert_eq!(outlined(&frame.commands, ColorToken::Down).len(), 1);
    assert_eq!(outlined(&frame.commands, ColorToken::Divider).len(), 1);
    // Zero spacing lengths fall back to 1px separator height without panicking.
    panel.lengths.set_length(LengthToken::SmallSpace, 0.0);
    panel.lengths.set_length(LengthToken::ThinLineWidth, 0.0);
    let measures = crate::measures::Measures::default();
    let ctx = crate::layout::Ctx::new(&panel.lengths, &panel.measure, &measures);
    assert!(
        crate::layout::menu_separator_height(ctx)
            .total_cmp(&1.0)
            .is_eq()
    );
}

fn offset_menu_button_panel() -> Panel<()> {
    fixed(|| {
        Widget::column(vec![
            Widget::text("Header"),
            Widget::row(vec![
                Widget::text("L"),
                Widget::menu_button(
                    MENU_BTN,
                    "Act",
                    vec![
                        MenuItem::with_shortcut("Copy", "Ctrl+C", Message::Pressed(1)),
                        MenuItem::separator(),
                        MenuItem::action("Cut", Message::Pressed(2)),
                    ],
                ),
            ]),
        ])
    })
}

#[test]
fn menu_button_exact_size_and_chevron_geometry() {
    let mut panel = offset_menu_button_panel();
    // "Header" is 12 + 8 gap => y=20. "L" is 6 + 8 gap => x=14.
    // "Act" is 18 + 2*8 (16) + 4 gap + 8 chevron = 46 wide, 20 tall.
    let btn_rect = find_node(&panel.tree(), MENU_BTN).expect("btn").rect;
    assert_eq!(btn_rect, rect(14.0, 20.0, 46.0, 20.0));
    let frame = panel.view();
    let chevrons: Vec<&[Point]> = flat(&frame.commands)
        .into_iter()
        .filter_map(|cmd| {
            if let Command::Polyline { points, .. } = cmd {
                Some(points.as_slice())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        chevrons,
        [&[
            Point::new(44.0, 28.0),
            Point::new(48.0, 32.0),
            Point::new(52.0, 28.0),
        ][..]]
    );
}

#[test]
fn menu_popover_exact_separator_shortcut_clips_and_boundary_hits() {
    let mut panel = offset_menu_button_panel();
    // Open menu: width = "Copy"(24) + LargeSpace(16) + "Ctrl+C"(36) + 2*pad(16) + 4 around = 100.
    panel.input(&press(20.0, 25.0));
    let pop = panel.view().popover.expect("open");
    assert_eq!(pop.rect, rect(14.0, 46.0, 100.0, 57.0));
    let dividers: Vec<[Point; 2]> = flat(&pop.commands)
        .into_iter()
        .filter_map(|cmd| {
            if let Command::Segments { stroke, segments } = cmd
                && stroke.color == Paint::Token(ColorToken::Divider)
            {
                Some(segments.clone())
            } else {
                None
            }
        })
        .flatten()
        .collect();
    assert_eq!(
        dividers,
        [[Point::new(18.0, 74.5), Point::new(110.0, 74.5)]]
    );
    let clips: Vec<Rect> = flat(&pop.commands)
        .into_iter()
        .filter_map(|cmd| {
            if let Command::Clip { rect, commands, .. } = cmd
                && matches!(commands[..], [Command::Text { .. }])
            {
                Some(*rect)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(clips[0], rect(26.0, 50.0, 24.0, 20.0));
    assert_eq!(clips[1], rect(66.0, 50.0, 36.0, 20.0));
    // Exact boundary click at y == 70.0 hits item 1 (separator), not item 0 ("Copy").
    assert!(panel.input(&press(30.0, 70.0)).messages.is_empty());
    // Exact boundary click at y == 79.0 hits item 2 ("Cut").
    assert_eq!(
        panel.input(&press(30.0, 79.0)).messages,
        [Message::Pressed(2)]
    );
}

#[test]
fn menu_popover_exact_clamping_for_point_anchors() {
    // Separator-only context menu has min width 2*pad = 16px, height = 9px, and 4px around.
    let mut sep_only = fixed(|| {
        Widget::context_menu(
            CTX_MENU,
            "Sep",
            Widget::text("AreaAreaArea"),
            vec![MenuItem::separator()],
        )
    });
    sep_only.input(&right_press(10.0, 5.0));
    assert_eq!(
        popover_rect(&mut sep_only),
        Some(rect(10.0, 5.0, 24.0, 17.0))
    );

    let mut ctx = fixed(|| {
        Widget::context_menu(
            CTX_MENU,
            "Ctx",
            Widget::column(vec![
                Widget::text("12345678901234567890"),
                Widget::text("12345678901234567890"),
                Widget::text("12345678901234567890"),
            ]),
            vec![
                MenuItem::action("TenLetters", Message::Pressed(1)),
                MenuItem::action("Two", Message::Pressed(2)),
            ],
        )
    });
    ctx.area.width = 100.0;
    ctx.area.height = 60.0;
    // Exact primary fit: 16 + 84 == 100, 12 + 48 == 60.
    ctx.input(&right_press(16.0, 12.0));
    assert_eq!(popover_rect(&mut ctx), Some(rect(16.0, 12.0, 84.0, 48.0)));
    ctx.input(&key(NamedKey::Escape));
    // Exact fallback == 0: 84 - 84 == 0, 48 - 48 == 0.
    ctx.input(&right_press(84.0, 48.0));
    assert_eq!(popover_rect(&mut ctx), Some(rect(0.0, 0.0, 84.0, 48.0)));
    ctx.input(&key(NamedKey::Escape));
    // Neither primary nor fallback fits: clamps to limit - size = (16, 12).
    ctx.input(&right_press(50.0, 30.0));
    assert_eq!(popover_rect(&mut ctx), Some(rect(16.0, 12.0, 84.0, 48.0)));
}

#[test]
fn menu_popover_exact_clamping_for_widget_anchors() {
    let mut btn = fixed(|| {
        Widget::column(vec![
            Widget::text("row1"),
            Widget::text("row2"),
            Widget::row(vec![
                Widget::Fill,
                Widget::menu_button(
                    MENU_BTN,
                    "Go",
                    vec![
                        MenuItem::action("TenLetters", Message::Pressed(1)),
                        MenuItem::action("Two", Message::Pressed(2)),
                    ],
                ),
                Widget::text("xx"),
            ]),
        ])
    });
    // In 130x80: "xx" is 12px + 8px gap => button sits at x=70..110 (not flush with 130 edge!).
    // Primary x=70+84=154>130 overflows, so fallback right-aligns to 70+40-84 = 26 (strictly < 46).
    btn.area.width = 130.0;
    btn.area.height = 88.0;
    btn.input(&press(80.0, 45.0));
    assert_eq!(popover_rect(&mut btn), Some(rect(26.0, 40.0, 84.0, 48.0)));

    let mut mid_btn = fixed(|| {
        Widget::column(vec![
            Widget::text("row1"),
            Widget::menu_button(
                MENU_BTN,
                "Go",
                vec![
                    MenuItem::action("TenLetters", Message::Pressed(1)),
                    MenuItem::action("Two", Message::Pressed(2)),
                ],
            ),
        ])
    });
    mid_btn.area.width = 120.0;
    mid_btn.area.height = 70.0;
    mid_btn.input(&press(10.0, 25.0));
    // Fits neither below nor above: clamps y to 70 - 48 = 22.
    assert_eq!(
        popover_rect(&mut mid_btn),
        Some(rect(0.0, 22.0, 84.0, 48.0))
    );
}

#[test]
fn menu_guards_on_secondary_click_manual_focus_and_context_removal() {
    struct CtxState {
        ctx_present: bool,
        btn_present: bool,
    }
    let mut panel = Panel::new(
        CtxState {
            ctx_present: true,
            btn_present: true,
        },
        |state| {
            let mut children = Vec::new();
            if state.btn_present {
                children.push(Widget::button(UNDER_BTN, "Stay", Message::Pressed(1)));
            }
            children.push(Widget::menu_button(MENU_BTN, "Btn", sample_items()));
            children.push(Widget::menu_button(SECOND_BTN, "Empty", Vec::new()));
            if state.ctx_present {
                children.push(Widget::context_menu(
                    CTX_MENU,
                    "Ctx",
                    Widget::text("Right click me"),
                    vec![MenuItem::action("Go", Message::Pressed(2))],
                ));
            }
            children.push(Widget::context_menu(
                INNER_CTX,
                "EmptyCtx",
                Widget::text("Empty ctx"),
                Vec::new(),
            ));
            Widget::column(children)
        },
        |_, _| {},
    );
    // Secondary click on MenuTrigger::Button (y=28..48) and on empty Context menu do not open.
    assert!(!panel.input(&right_press(10.0, 35.0)).used);
    assert!(!panel.input(&right_press(10.0, 108.0)).used);

    // Manually focusing an empty MenuButton or a Context menu and pressing Enter does not open.
    panel.ui.set_focus(Some(SECOND_BTN));
    assert!(!panel.input(&key(NamedKey::Enter)).used);
    panel.ui.set_focus(Some(CTX_MENU));
    assert!(!panel.input(&key(NamedKey::Enter)).used);

    // Focus UNDER_BTN, open CTX_MENU (y=84..96), then remove CTX_MENU: settle restores UNDER_BTN!
    panel.ui.set_focus(Some(UNDER_BTN));
    panel.input(&right_press(10.0, 88.0));
    assert!(popover_rect(&mut panel).is_some());
    panel.state.ctx_present = false;
    assert_eq!(popover_rect(&mut panel), None);
    assert_eq!(panel.ui.focus(), Some(UNDER_BTN));
}

#[test]
fn button_inside_context_menu_passes_click_when_closed_and_swallows_release_when_open() {
    let mut panel = fixed(|| {
        Widget::context_menu(
            CTX_MENU,
            "Button menu",
            Widget::button(UNDER_BTN, "Click", Message::Pressed(10)),
            vec![MenuItem::action("Inspect", Message::Pressed(20))],
        )
    });
    // Closed: primary press + release passes through to the wrapped button.
    assert_eq!(
        panel.inputs(&[press(10.0, 10.0), release(10.0, 10.0)]),
        [Message::Pressed(10)]
    );

    // Primary press -> secondary press (opens menu) -> primary release must NOT fire the button.
    panel.input(&press(10.0, 10.0));
    panel.input(&right_press(10.0, 10.0));
    assert!(popover_rect(&mut panel).is_some());
    let rel = panel.input(&release(10.0, 10.0));
    assert!(rel.used && rel.messages.is_empty());
    assert!(popover_rect(&mut panel).is_some());

    // Secondary release and other mouse buttons are swallowed while menu is open.
    let sec_rel = panel.input(&pointer(
        PointerAction::Released(MouseButton::Secondary),
        10.0,
        10.0,
    ));
    let mid_press = panel.input(&pointer(
        PointerAction::Pressed(MouseButton::Middle),
        10.0,
        10.0,
    ));
    assert!(sec_rel.used && mid_press.used);

    // Closing via Escape leaves secondary release unused when no menu is open.
    panel.input(&key(NamedKey::Escape));
    assert!(
        !panel
            .input(&pointer(
                PointerAction::Released(MouseButton::Secondary),
                10.0,
                10.0,
            ))
            .used
    );

    // Opening the menu clears pressed state so releasing even after Escape does not click.
    panel.input(&press(10.0, 10.0));
    panel.input(&right_press(10.0, 10.0));
    panel.input(&key(NamedKey::Escape));
    assert!(panel.input(&release(10.0, 10.0)).messages.is_empty());
}

#[test]
fn pointer_left_while_menu_open_clears_highlight_and_consumes_event() {
    let mut panel = fixed(|| Widget::menu_button(MENU_BTN, "Actions", sample_items()));
    panel.input(&press(10.0, 10.0));
    let hov = panel.input(&moved(15.0, 111.0));
    assert_eq!(hov.cursor, Cursor::Hand);
    let pop = panel.view().popover.expect("open");
    assert!(!filled(&pop.commands, ColorToken::Hover).is_empty());

    let left = panel.input(&pointer(PointerAction::Left, 15.0, 111.0));
    assert!(left.used && left.redraw && left.cursor == Cursor::Arrow);
    let pop = panel.view().popover.expect("still open");
    assert!(filled(&pop.commands, ColorToken::Hover).is_empty());

    // A second PointerAction::Left with no highlight stays used without requesting a redraw.
    let left_again = panel.input(&pointer(PointerAction::Left, 15.0, 111.0));
    assert!(left_again.used && !left_again.redraw && left_again.cursor == Cursor::Arrow);
}

#[test]
fn dropdown_and_menu_keep_only_one_popover_open() {
    let mut panel = fixed(|| {
        Widget::column(vec![
            Widget::row(vec![
                Widget::dropdown(
                    DROPDOWN,
                    "Mode",
                    vec!["One".into(), "Two".into()],
                    0,
                    Message::Chose,
                ),
                Widget::menu_button(
                    MENU_BTN,
                    "Actions",
                    vec![MenuItem::action("Run", Message::Pressed(1))],
                ),
            ]),
            Widget::context_menu(
                CTX_MENU,
                "Ctx",
                Widget::text("Context region"),
                vec![MenuItem::action("Ctx act", Message::Pressed(2))],
            ),
        ])
    });
    let drop_rect = find_node(&panel.tree(), DROPDOWN).expect("dropdown").rect;
    let menu_rect = find_node(&panel.tree(), MENU_BTN).expect("menu").rect;
    let ctx_rect = find_node(&panel.tree(), CTX_MENU).expect("ctx").rect;

    // Dropdown open -> clicking menu button closes dropdown and opens only the menu.
    panel.input(&press(drop_rect.x + 5.0, drop_rect.y + 5.0));
    assert_eq!(
        texts(&panel.view().popover.expect("drop").commands),
        ["One", "Two"]
    );
    panel.input(&press(menu_rect.x + 5.0, menu_rect.y + 5.0));
    assert_eq!(
        texts(&panel.view().popover.expect("menu").commands),
        ["Run"]
    );
    let tree = panel.tree();
    assert!(!find_node(&tree, DROPDOWN).expect("d").states.expanded);
    assert!(find_node(&tree, MENU_BTN).expect("m").states.expanded);

    // Menu open -> clicking dropdown dismisses menu without opening dropdown.
    panel.input(&press(drop_rect.x + 5.0, drop_rect.y + 5.0));
    assert_eq!(popover_rect(&mut panel), None);

    // Dropdown open -> secondary-clicking context menu replaces dropdown with context menu.
    panel.input(&press(drop_rect.x + 5.0, drop_rect.y + 5.0));
    panel.input(&right_press(ctx_rect.x + 5.0, ctx_rect.y + 5.0));
    assert_eq!(
        texts(&panel.view().popover.expect("ctx").commands),
        ["Ctx act"]
    );
    let tree = panel.tree();
    assert!(!find_node(&tree, DROPDOWN).expect("d").states.expanded);
    assert!(find_node(&tree, CTX_MENU).expect("c").states.expanded);
}

#[test]
fn touch_pending_scroll_and_menu_tap_trailing_move_do_not_leak() {
    // Pending touch scroll inside context-menu list: opening menu cancels touch so drag does not
    // scroll underneath or lose restore_focus.
    let mut ctx_panel = fixed(|| {
        Widget::column(vec![
            Widget::button(UNDER_BTN, "Focus", Message::Pressed(99)),
            Widget::context_menu(
                CTX_MENU,
                "List menu",
                Widget::List(List {
                    key: LIST,
                    rows: rows("row ", 10),
                    selected: None,
                    shown: 3,
                    label: "Rows".into(),
                    on_select: Some(Handler::new(Message::Selected)),
                }),
                vec![MenuItem::action("Act", Message::Pressed(1))],
            ),
        ])
    });
    ctx_panel.ui.set_focus(Some(UNDER_BTN));
    ctx_panel.input(&touch(TouchPhase::Started, 1, 20.0, 60.0));
    ctx_panel.input(&right_press(20.0, 60.0));
    ctx_panel.inputs(&[
        touch(TouchPhase::Moved, 1, 20.0, 20.0),
        touch(TouchPhase::Ended, 1, 20.0, 20.0),
    ]);
    assert!(ctx_panel.ui.state.scroll(LIST).total_cmp(&0.0).is_eq());
    assert!(popover_rect(&mut ctx_panel).is_some());
    ctx_panel.input(&key(NamedKey::Escape));
    assert_eq!(ctx_panel.ui.focus(), Some(UNDER_BTN));

    // Touch-tap on enabled menu item closes menu and ignores trailing move over widget below.
    let mut btn_panel = fixed(|| {
        Widget::column(vec![
            Widget::menu_button(MENU_BTN, "Actions", sample_items()),
            Widget::button(UNDER_BTN, "Mid", Message::Pressed(98)),
            Widget::button(SECOND_BTN, "Below", Message::Pressed(99)),
        ])
    });
    btn_panel.input(&press(10.0, 10.0));
    let started = btn_panel.input(&touch(TouchPhase::Started, 2, 15.0, 60.0));
    assert_eq!(started.messages, [Message::Pressed(1)]);
    assert_eq!(popover_rect(&mut btn_panel), None);
    let moved_after = btn_panel.input(&touch(TouchPhase::Moved, 2, 15.0, 62.0));
    let ended_after = btn_panel.input(&touch(TouchPhase::Ended, 2, 15.0, 62.0));
    assert!(moved_after.used && ended_after.used && ended_after.messages.is_empty());
    assert!(filled(&btn_panel.view().commands, ColorToken::Hover).is_empty());

    // Touch-start on disabled menu item keeps menu open so dragging updates menu highlight.
    btn_panel.input(&press(10.0, 10.0));
    btn_panel.input(&touch(TouchPhase::Started, 3, 15.0, 35.0));
    btn_panel.input(&touch(TouchPhase::Moved, 3, 15.0, 111.0));
    let pop = btn_panel.view().popover.expect("still open");
    assert_eq!(
        filled(&pop.commands, ColorToken::Hover),
        [rect(4.0, 108.0, pop.rect.width - 8.0, 20.0)]
    );
    assert!(
        btn_panel
            .input(&touch(TouchPhase::Ended, 3, 15.0, 111.0))
            .used
    );
}

/// A strip one line and its padding tall and 300 wide, with a menu button at its right
/// end, whose popovers may fill `bounds`.
fn strip(bounds: Option<Rect>) -> Panel<()> {
    let mut panel = fixed(|| {
        Widget::row(vec![
            Widget::Fill,
            Widget::menu_button(
                MENU_BTN,
                "Layout",
                vec![
                    MenuItem::action("Split", Message::Pressed(1)),
                    MenuItem::action("Grid", Message::Pressed(2)),
                ],
            ),
        ])
    });
    panel.area.height = 20.0;
    panel.ui.set_popover_bounds(bounds);
    panel
}

/// Opens the strip's menu and gives its button's and popover's rectangles.
fn open_strip_menu(panel: &mut Panel<()>) -> (Rect, Rect) {
    let button = find_node(&panel.tree(), MENU_BTN).expect("the button").rect;
    panel.input(&press(button.x + 5.0, button.y + 5.0));
    let popover = popover_rect(panel).expect("the menu opens");
    (button, popover)
}

#[test]
#[expect(
    clippy::float_cmp,
    reason = "the places are whole pixels, exact in f32"
)]
fn a_menu_in_a_strip_opens_below_its_button_into_the_bounds_it_is_given() {
    // The window under the strip, which a shell's top bar gives its `Ui` (#695).
    let mut panel = strip(Some(rect(0.0, 0.0, 300.0, 400.0)));
    let (button, popover) = open_strip_menu(&mut panel);
    assert_eq!(
        popover.y,
        button.y + button.height + 6.0,
        "6 under the button"
    );
    assert!(
        popover.x + popover.width <= 300.0,
        "inside the bounds: {popover:?}"
    );
    // Two entries 20 tall from 30: "Grid", the second, is from 50 to 70.
    let grid = popover.y + 4.0 + 1.5 * 20.0;
    assert_eq!(
        panel.inputs(&[press(popover.x + 5.0, grid), release(popover.x + 5.0, grid)]),
        [Message::Pressed(2)],
        "a press below the strip picks the entry"
    );
}

#[test]
#[expect(
    clippy::float_cmp,
    reason = "the places are whole pixels, exact in f32"
)]
fn a_menu_in_a_strip_flips_above_only_when_there_is_no_room_below() {
    // The strip at the bottom of the window: 200 of room above it, none below.
    let mut panel = strip(Some(rect(0.0, -200.0, 300.0, 220.0)));
    let (button, popover) = open_strip_menu(&mut panel);
    assert_eq!(
        popover.y + popover.height,
        button.y - 6.0,
        "6 above the button"
    );
    let tree = panel.tree();
    let menu = find_node(&tree, MENU_BTN.child(u64::MAX)).map(|node| node.rect);
    assert_eq!(
        menu,
        Some(popover),
        "the screen reader's menu is where it is drawn"
    );
}

#[test]
#[expect(
    clippy::float_cmp,
    reason = "the places are whole pixels, exact in f32"
)]
fn without_bounds_a_menu_stays_inside_the_area() {
    for bounds in [
        None,
        // Bounds that don't count, 100 down so that using them would move the menu.
        Some(rect(0.0, 100.0, f32::NAN, 400.0)),
        // Not finite, though its size is: each half of the check refuses bounds on its own.
        Some(rect(f32::NAN, 100.0, 300.0, 400.0)),
        Some(rect(0.0, 100.0, 300.0, 0.0)),
        Some(rect(0.0, 100.0, 0.0, 400.0)),
    ] {
        let mut panel = strip(bounds);
        let (_, popover) = open_strip_menu(&mut panel);
        assert!(
            popover.y >= 0.0 && popover.x >= 0.0,
            "{bounds:?} keeps it in the 300 by 20 area: {popover:?}"
        );
        assert_eq!(
            popover.y, 0.0,
            "{bounds:?}: the 40-tall menu is taller than the 20-tall area, so it sits at the top"
        );
    }
}

#[test]
#[expect(
    clippy::float_cmp,
    reason = "the places are whole pixels, exact in f32"
)]
fn a_dropdown_in_a_strip_opens_below_it_into_the_bounds() {
    let build = || {
        Widget::dropdown(
            DROPDOWN,
            "Source",
            vec!["close".into(), "open".into()],
            0,
            Message::Chose,
        )
    };
    let mut panel = fixed(build);
    panel.area.height = 20.0;
    panel
        .ui
        .set_popover_bounds(Some(rect(0.0, -100.0, 300.0, 400.0)));
    panel.inputs(&[press(5.0, 5.0), release(5.0, 5.0)]);
    let below = popover_rect(&mut panel).expect("the dropdown opens");
    assert_eq!(below.y, 26.0, "below, in the bounds");
    panel
        .ui
        .set_popover_bounds(Some(rect(0.0, -100.0, 300.0, 130.0)));
    let above = popover_rect(&mut panel).expect("still open");
    assert_eq!(
        above.y, -54.0,
        "two options of 20 with 4 around them above, with no room below"
    );
}
