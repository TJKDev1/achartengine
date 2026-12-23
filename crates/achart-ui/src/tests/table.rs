use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use achart_draw::input::{
    Input, Key as KeyName, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, TextEvent,
    TouchPhase, WheelDelta, WheelEvent,
};
use achart_draw::semantic::{Node, Role, Sort};
use achart_draw::theme::{ColorToken, LengthToken, WeightToken};
use achart_draw::{Command, Paint, Point, Rect, Weight};

use super::{filled, flat, outlined, rect, texts};
use crate::layout::{MAX_COLUMN_WIDTH, clamp_column_width, min_column_width};
use crate::testing::{
    Message, Panel, fixed, key, key_with, moved, pointer, press, release, touch, wheel,
};
use crate::widget::{Column, Handler, Scroll, Table, TableRows};
use crate::{Cursor, Key, Roles, Widget};

const TABLE: Key = Key(60);

fn header_key(column: usize) -> Key {
    Table::<Message> {
        key: TABLE,
        columns: Vec::new(),
        rows: &[[""; 0]; 0],
        selected: None,
        shown: 0,
        label: "".into(),
        on_select: None,
        on_sort: None,
        on_resize: None,
    }
    .header_key(column)
}

struct Watchlist {
    widths: [f32; 3],
    sort_col: usize,
    sort_dir: Sort,
    selected: Option<usize>,
    rows: Vec<[String; 3]>,
    shown: usize,
    present: bool,
    resizable: [bool; 3],
    sortable: [bool; 3],
}

impl Watchlist {
    fn new(row_count: usize) -> Self {
        let rows = (0..row_count)
            .map(|i| {
                [
                    format!("SYM{i}"),
                    format!("{}.00", 100 + i),
                    format!("+{i}%"),
                ]
            })
            .collect();
        Self {
            widths: [100.0, 80.0, 60.0],
            sort_col: 0,
            sort_dir: Sort::Ascending,
            selected: None,
            rows,
            shown: 4,
            present: true,
            resizable: [true, true, true],
            sortable: [true, true, false],
        }
    }

    fn columns(&self) -> Vec<Column<'static>> {
        let names = ["Symbol", "Last", "Chg"];
        names
            .into_iter()
            .enumerate()
            .map(|(i, heading)| Column {
                heading: Cow::Borrowed(heading),
                width: self.widths[i],
                sort: if i == self.sort_col {
                    self.sort_dir
                } else {
                    Sort::None
                },
                sortable: self.sortable[i],
                resizable: self.resizable[i],
            })
            .collect()
    }
}

impl TableRows for Watchlist {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn cell(&self, row: usize, column: usize) -> Cow<'_, str> {
        self.rows
            .get(row)
            .and_then(|cells| cells.get(column))
            .map_or(Cow::Borrowed(""), |s| Cow::Borrowed(s.as_str()))
    }

    fn key(&self, index: usize) -> Option<Key> {
        self.rows
            .get(index)
            .map(|cells| Key::named(cells[0].as_str()))
    }
}

fn build_watchlist(state: &Watchlist) -> Widget<'_, Message> {
    if !state.present {
        return Widget::text("Gone");
    }
    Widget::Table(Table {
        key: TABLE,
        columns: state.columns(),
        rows: state,
        selected: state.selected,
        shown: state.shown,
        label: "Watchlist".into(),
        on_select: Some(Handler::new(Message::Selected)),
        on_sort: Some(Handler::new(Message::Sorted)),
        on_resize: Some(Handler::new(|(col, width)| Message::Resized(col, width))),
    })
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "matches Panel::new apply callback signature"
)]
fn apply_watchlist(state: &mut Watchlist, message: Message) {
    match message {
        Message::Selected(row) => state.selected = Some(row),
        Message::Sorted(col) => {
            if state.sort_col == col {
                state.sort_dir = match state.sort_dir {
                    Sort::None | Sort::Descending => Sort::Ascending,
                    Sort::Ascending => Sort::Descending,
                };
            } else {
                state.sort_col = col;
                state.sort_dir = Sort::Ascending;
            }
        }
        Message::Resized(col, width) => {
            if let Some(slot) = state.widths.get_mut(col) {
                *slot = width;
            }
        }
        Message::Pressed(_)
        | Message::Toggled(_)
        | Message::Typed(_)
        | Message::Submitted
        | Message::Number(_)
        | Message::Chose(_) => {}
    }
}

fn watchlist_panel(row_count: usize) -> Panel<Watchlist> {
    Panel::new(Watchlist::new(row_count), build_watchlist, apply_watchlist)
}

/// The weight of the cell or heading that reads `text`, which `commands` draw once.
fn weight_of(commands: &[Command], text: &str) -> Weight {
    let mut found = Vec::new();
    for command in flat(commands) {
        if let Command::Text {
            content, weight, ..
        } = command
            && content == text
        {
            found.push(*weight);
        }
    }
    assert_eq!(found.len(), 1, "{text:?} once");
    found[0]
}

#[test]
fn a_tables_rows_are_in_the_weights_of_its_roles() {
    let mut panel = watchlist_panel(3);
    panel.state.selected = Some(1);
    let weights = |panel: &mut Panel<Watchlist>| {
        let commands = panel.view().commands;
        ["100.00", "101.00"].map(|cell| weight_of(&commands, cell))
    };
    let tokens = |row: WeightToken, selected: WeightToken| [row, selected].map(Weight::Token);
    assert_eq!(
        weights(&mut panel),
        tokens(WeightToken::Text, WeightToken::Selected),
        "by default"
    );
    // Two weights that no row has by default, so neither can be hard-coded.
    panel.ui.set_roles(Roles {
        row_weight: WeightToken::Label,
        selected_row_weight: WeightToken::Strong,
        ..Roles::default()
    });
    assert_eq!(
        weights(&mut panel),
        tokens(WeightToken::Label, WeightToken::Strong)
    );
}

fn find_node(node: &Node, id: Key) -> Option<&Node> {
    if node.id == id.0 {
        return Some(node);
    }
    node.children.iter().find_map(|child| find_node(child, id))
}

fn segment_colors(commands: &[Command]) -> Vec<Paint> {
    flat(commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Segments { stroke, .. } => Some(stroke.color),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect()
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

fn polylines(commands: &[Command]) -> Vec<&[Point]> {
    flat(commands)
        .into_iter()
        .filter_map(|command| {
            if let Command::Polyline { points, .. } = command {
                Some(points.as_slice())
            } else {
                None
            }
        })
        .collect()
}

/// Counts every `cell()` read to prove off-screen rows are never touched.
struct CountingRows {
    total: usize,
    read_rows: RefCell<Vec<usize>>,
}

impl CountingRows {
    fn new(total: usize) -> Self {
        Self {
            total,
            read_rows: RefCell::new(Vec::new()),
        }
    }

    fn take_rows(&self) -> Vec<usize> {
        let mut rows = core::mem::take(&mut *self.read_rows.borrow_mut());
        rows.sort_unstable();
        rows.dedup();
        rows
    }
}

impl TableRows for CountingRows {
    fn len(&self) -> usize {
        self.total
    }

    fn cell(&self, row: usize, column: usize) -> Cow<'_, str> {
        self.read_rows.borrow_mut().push(row);
        Cow::Owned(format!("r{row}c{column}"))
    }
}

#[test]
fn table_reads_and_draws_only_visible_rows_out_of_hundred_thousand() {
    let mut panel = Panel::new(
        CountingRows::new(100_000),
        |rows| {
            Widget::Table(Table {
                key: TABLE,
                columns: vec![Column::new("A", 100.0), Column::new("B", 100.0)],
                rows,
                selected: None,
                shown: 4,
                label: "Big".into(),
                on_select: Some(Handler::new(Message::Selected)),
                on_sort: None,
                on_resize: None,
            })
        },
        |_, _| {},
    );
    panel.ui.set_semantic_tree(false);
    let frame = panel.view();
    assert_eq!(panel.state.take_rows(), [0, 1, 2, 3, 4]);
    let drawn = texts(&frame.commands);
    assert!(drawn.contains(&String::from("r0c0")));
    assert!(!drawn.contains(&String::from("r5c0")));

    // Scroll down 500 rows with the wheel: only rows 500..=504 are read.
    let scrolled = panel.input(&wheel(10.0, 40.0, -500.0));
    assert!(scrolled.used && scrolled.redraw);
    panel.state.take_rows();
    let frame = panel.view();
    assert_eq!(panel.state.take_rows(), [500, 501, 502, 503, 504]);
    let drawn = texts(&frame.commands);
    assert!(drawn.contains(&String::from("r500c0")));
    assert!(!drawn.contains(&String::from("r499c0")));
    assert!(!drawn.contains(&String::from("r505c0")));
}

#[test]
fn table_header_sort_click_keyboard_indicators_and_semantic_tree() {
    let mut panel = watchlist_panel(6);
    let tree = panel.tree();
    let table_node = find_node(&tree, TABLE).expect("table node");
    assert_eq!(table_node.role, Role::Table);
    assert_eq!(table_node.name, "Watchlist");
    assert_eq!(table_node.rect, rect(0.0, 0.0, 300.0, 100.0));
    assert_eq!(table_node.children.len(), 6, "header row + 5 visible rows");

    let header_row = &table_node.children[0];
    assert_eq!(header_row.role, Role::Row);
    let sorts: Vec<_> = header_row
        .children
        .iter()
        .map(|h| (h.role, h.name.as_str(), h.states.sort, h.states.disabled))
        .collect();
    assert_eq!(
        sorts,
        [
            (Role::ColumnHeader, "Symbol", Sort::Ascending, false),
            (Role::ColumnHeader, "Last", Sort::None, false),
            (Role::ColumnHeader, "Chg", Sort::None, true),
        ]
    );
    let body_row = &table_node.children[1];
    assert_eq!(body_row.role, Role::Row);
    let cells: Vec<_> = body_row
        .children
        .iter()
        .map(|c| (c.role, c.name.as_str(), c.value.as_str()))
        .collect();
    assert_eq!(
        cells,
        [
            (Role::Cell, "Symbol", "SYM0"),
            (Role::Cell, "Last", "100.00"),
            (Role::Cell, "Chg", "+0%"),
        ]
    );

    // Click column 0 heading -> flips Ascending to Descending.
    let sorted = panel.input(&press(40.0, 10.0));
    assert_eq!(sorted.messages, [Message::Sorted(0)]);
    assert_eq!(panel.state.sort_dir, Sort::Descending);
    assert_eq!(panel.ui.focus(), Some(header_key(0)));
    let view = panel.view();
    let chevrons = polylines(&view.commands);
    assert_eq!(chevrons.len(), 1, "one sort chevron");
    // Descending chevron tip is below its outer points.
    assert!(chevrons[0][1].y > chevrons[0][0].y);

    // Click unsortable column 2 heading -> sends nothing and clears focus.
    let unsortable = panel.input(&press(210.0, 10.0));
    assert!(unsortable.messages.is_empty());
    assert_eq!(panel.ui.focus(), None);
}

#[test]
fn table_tab_order_visits_sortable_headers_then_body_and_sorts_with_enter_or_space() {
    let mut panel = watchlist_panel(6);
    let header0 = header_key(0);
    let header1 = header_key(1);

    panel.input(&key(NamedKey::Tab));
    assert_eq!(panel.ui.focus(), Some(header0));
    assert!(find_node(&panel.tree(), header0).is_some_and(|n| n.states.focused));

    // Repeated Enter is consumed without firing a second sort.
    let repeated = Input::Key(KeyEvent {
        key: KeyName::Named(NamedKey::Enter),
        unmodified: KeyName::Named(NamedKey::Enter),
        state: KeyState::Repeated,
        modifiers: Modifiers::NONE,
    });
    let rep = panel.input(&repeated);
    assert!(rep.used && rep.messages.is_empty());

    assert_eq!(panel.inputs(&[key(NamedKey::Enter)]), [Message::Sorted(0)]);
    assert_eq!(panel.state.sort_dir, Sort::Descending);

    // Tab skips unsortable column 2 and moves from header 1 to table body.
    panel.input(&key(NamedKey::Tab));
    assert_eq!(panel.ui.focus(), Some(header1));
    assert_eq!(panel.inputs(&[key(NamedKey::Space)]), [Message::Sorted(1)]);
    assert_eq!(
        (panel.state.sort_col, panel.state.sort_dir),
        (1, Sort::Ascending)
    );
    // Ascending chevron tip is above its outer points.
    let view = panel.view();
    let chevrons = polylines(&view.commands);
    assert!(chevrons[0][1].y < chevrons[0][0].y);

    panel.input(&key(NamedKey::Tab));
    assert_eq!(panel.ui.focus(), Some(TABLE), "skips unsortable col 2");
    panel.input(&key_with(NamedKey::Tab, Modifiers::SHIFT));
    assert_eq!(
        panel.ui.focus(),
        Some(header1),
        "Shift+Tab returns to col 1"
    );
}

#[test]
fn table_column_resize_hover_drag_clamp_and_cancel() {
    let mut panel = watchlist_panel(5);
    // Column 0 right edge sits at x = 100.
    let over_cell = panel.input(&moved(50.0, 10.0));
    assert_eq!(over_cell.cursor, Cursor::Hand, "sortable header");
    let over_edge = panel.input(&moved(99.0, 10.0));
    assert_eq!(over_edge.cursor, Cursor::ResizeLeftRight);
    assert!(over_edge.redraw && over_edge.used);
    assert!(
        segment_colors(&panel.view().commands).contains(&Paint::Token(ColorToken::Accent)),
        "active resize divider highlighted"
    );
    let over_right_side = panel.input(&moved(102.0, 10.0));
    assert_eq!(over_right_side.cursor, Cursor::ResizeLeftRight);

    // Press on edge does not sort; dragging right grows column 0 by +40px.
    let pressed = panel.input(&press(100.0, 10.0));
    assert!(pressed.used && pressed.messages.is_empty());
    assert_eq!(pressed.cursor, Cursor::ResizeLeftRight);
    let grew = panel.input(&moved(140.0, 10.0));
    assert_eq!(grew.messages, [Message::Resized(0, 140.0)]);
    assert_eq!(grew.cursor, Cursor::ResizeLeftRight);
    assert!((panel.state.widths[0] - 140.0).abs() < 1e-6);

    // Non-finite drag coordinates are ignored without corrupting width.
    let nan_move = panel.input(&moved(f32::NAN, 10.0));
    assert!(nan_move.used && nan_move.messages.is_empty());
    assert_eq!(nan_move.cursor, Cursor::ResizeLeftRight);

    // Dragging far left clamps to min_column_width (28px with base lengths).
    let shrunk = panel.input(&moved(-500.0, 10.0));
    assert_eq!(shrunk.messages, [Message::Resized(0, 28.0)]);
    // Further drag while already clamped emits no duplicate message.
    let clamped = panel.input(&moved(-600.0, 10.0));
    assert!(clamped.used && clamped.messages.is_empty());

    // Dragging far right clamps to MAX_COLUMN_WIDTH (4096px).
    let maxed = panel.input(&moved(10_000.0, 10.0));
    assert_eq!(maxed.messages, [Message::Resized(0, MAX_COLUMN_WIDTH)]);

    // Releasing ends resize without sorting and updates cursor at release point.
    let released = panel.input(&release(20.0, 10.0));
    assert!(released.used && released.redraw && released.messages.is_empty());
    assert_eq!(released.cursor, Cursor::Hand);
}

#[test]
fn table_resize_cleans_up_on_focus_loss_widget_removal_and_non_resizable_columns() {
    let mut panel = watchlist_panel(4);
    panel.state.resizable[1] = false;
    // Column 1 right edge is at 100 + 80 = 180; not resizable, so cursor is Hand over col 1.
    let non_res = panel.input(&moved(179.0, 10.0));
    assert_eq!(non_res.cursor, Cursor::Hand);

    // Start dragging column 0, then lose focus: drag ends and cursor resets cleanly.
    panel.input(&press(100.0, 10.0));
    assert!(panel.ui.resize.is_some());
    let lost = panel.text(&TextEvent::FocusLost);
    assert_eq!(lost.cursor, Cursor::Arrow);
    assert!(panel.ui.resize.is_none());
    assert!(panel.input(&moved(150.0, 10.0)).messages.is_empty());

    // Start dragging column 0, then remove the table from the tree: settle clears resize & cursor.
    panel.input(&press(100.0, 10.0));
    assert!(panel.ui.resize.is_some());
    panel.state.present = false;
    panel.view();
    assert!(panel.ui.resize.is_none());
    assert_eq!(panel.ui.cursor, Cursor::Arrow);

    // Start dragging column 0, then mark it non-resizable: settle clears resize & cursor.
    panel.state.present = true;
    panel.view();
    panel.input(&press(100.0, 10.0));
    assert!(panel.ui.resize.is_some());
    panel.state.resizable[0] = false;
    panel.view();
    assert!(panel.ui.resize.is_none());
    assert_eq!(panel.ui.cursor, Cursor::Arrow);

    // Tabbing while resizing clears resize and resets cursor via move_focus.
    panel.state.resizable[0] = true;
    panel.view();
    panel.input(&press(100.0, 10.0));
    let tabbed = panel.input(&key(NamedKey::Tab));
    assert!(panel.ui.resize.is_none());
    assert_eq!(tabbed.cursor, Cursor::Arrow);
}

#[test]
fn resize_only_table_works_even_without_select_or_sort_handlers() {
    let mut panel = Panel::new(
        [100.0_f32, 80.0],
        |widths| {
            Widget::Table(Table {
                key: TABLE,
                columns: vec![Column::new("A", widths[0]), Column::new("B", widths[1])],
                rows: &[["x", "y"]],
                selected: None,
                shown: 2,
                label: "Resize only".into(),
                on_select: None,
                on_sort: None,
                on_resize: Some(Handler::new(|(c, w)| Message::Resized(c, w))),
            })
        },
        |widths, msg| {
            if let Message::Resized(c, w) = msg {
                widths[c] = w;
            }
        },
    );
    assert!(
        !find_node(&panel.tree(), TABLE)
            .expect("table")
            .states
            .disabled
    );
    assert!(
        !paints(&panel.view().commands).contains(&Paint::Token(ColorToken::TextFaint)),
        "resize-only table draws active text"
    );
    assert_eq!(
        panel.input(&moved(100.0, 10.0)).cursor,
        Cursor::ResizeLeftRight
    );
    assert_eq!(panel.input(&moved(50.0, 10.0)).cursor, Cursor::Arrow);
    panel.input(&press(100.0, 10.0));
    assert_eq!(
        panel.input(&moved(125.0, 10.0)).messages,
        [Message::Resized(0, 125.0)]
    );
    panel.input(&release(125.0, 10.0));
    assert!((panel.state[0] - 125.0).abs() < 1e-6);
}

#[test]
fn table_with_on_resize_but_no_resizable_columns_is_disabled() {
    let mut fixed_cols = fixed(|| {
        Widget::Table(Table {
            key: TABLE,
            columns: vec![Column {
                heading: "Fixed".into(),
                width: 100.0,
                sort: Sort::None,
                sortable: false,
                resizable: false,
            }],
            rows: &[["cell"]],
            selected: None,
            shown: 1,
            label: "Fixed".into(),
            on_select: None,
            on_sort: None,
            on_resize: Some(Handler::new(|(c, w)| Message::Resized(c, w))),
        })
    });
    assert!(
        find_node(&fixed_cols.tree(), TABLE)
            .expect("table")
            .states
            .disabled
    );
    assert!(paints(&fixed_cols.view().commands).contains(&Paint::Token(ColorToken::TextFaint)));
}

#[test]
fn table_row_selection_keyboard_navigation_and_wheel_scroll() {
    let mut panel = watchlist_panel(20);
    // Header is 0..20, rows start at y=20 (each 20px tall).
    assert_eq!(panel.inputs(&[press(10.0, 65.0)]), [Message::Selected(2)]);
    assert_eq!(panel.ui.focus(), Some(TABLE));
    let keys = [key(NamedKey::ArrowDown), key(NamedKey::ArrowDown)];
    assert_eq!(
        panel.inputs(&keys),
        [Message::Selected(3), Message::Selected(4)]
    );
    // Row 4 scrolled into view at the bottom of the 4-row body (y = 20 + 3*20 = 80).
    let frame = panel.view();
    assert_eq!(
        filled(&frame.commands, ColorToken::SelectedRow),
        [rect(0.0, 80.0, 300.0, 20.0)]
    );
    assert_eq!(
        filled(&frame.commands, ColorToken::SelectedRowMark),
        [rect(0.0, 80.0, 2.0, 20.0)]
    );
    assert_eq!(panel.inputs(&[key(NamedKey::End)]), [Message::Selected(19)]);
    assert_eq!(
        panel.inputs(&[
            key(NamedKey::PageUp),
            key(NamedKey::Home),
            key(NamedKey::PageDown)
        ]),
        [
            Message::Selected(15),
            Message::Selected(0),
            Message::Selected(4)
        ]
    );
    assert!((panel.ui.state.scroll(TABLE) - 20.0).abs() < 1e-6);

    // Wheel pixel scroll adds 40px to the 20px offset from PageDown, then clamps at bottom.
    let px = Input::Wheel(WheelEvent {
        point: Point::new(10.0, 40.0),
        delta: WheelDelta::Pixels { x: 0.0, y: -40.0 },
        modifiers: Modifiers::NONE,
    });
    assert!(panel.input(&px).used);
    assert!((panel.ui.state.scroll(TABLE) - 60.0).abs() < 1e-6);
    assert!(panel.input(&wheel(10.0, 40.0, -500.0)).used);
    assert!(!panel.input(&wheel(10.0, 40.0, -1.0)).used, "clamped");
}

#[test]
fn table_touch_drag_scrolls_body_while_header_taps_and_resizes() {
    let mut panel = watchlist_panel(20);
    // Short tap in body selects row 1 (y = 40..60).
    let tap = panel.inputs(&[
        touch(TouchPhase::Started, 1, 20.0, 45.0),
        touch(TouchPhase::Moved, 1, 20.0, 42.0),
        touch(TouchPhase::Ended, 1, 20.0, 42.0),
    ]);
    assert_eq!(tap, [Message::Selected(1)]);

    // Upward drag in body past 8px scrolls body without selecting.
    let drag = panel.inputs(&[
        touch(TouchPhase::Started, 2, 20.0, 60.0),
        touch(TouchPhase::Moved, 2, 20.0, 20.0),
        touch(TouchPhase::Ended, 2, 20.0, 20.0),
    ]);
    assert!(drag.is_empty());
    assert!((panel.ui.state.scroll(TABLE) - 40.0).abs() < 1e-6);

    // Touch tap on header sorts immediately without drag-scrolling.
    let sort_tap = panel.inputs(&[
        touch(TouchPhase::Started, 3, 40.0, 10.0),
        touch(TouchPhase::Ended, 3, 40.0, 10.0),
    ]);
    assert_eq!(sort_tap, [Message::Sorted(0)]);

    // Touch drag on resize handle resizes column 0 and cancels cleanly on Cancelled.
    let resize_drag = panel.inputs(&[
        touch(TouchPhase::Started, 4, 100.0, 10.0),
        touch(TouchPhase::Moved, 4, 130.0, 10.0),
        touch(TouchPhase::Cancelled, 4, 130.0, 10.0),
    ]);
    assert_eq!(resize_drag, [Message::Resized(0, 130.0)]);
    assert!(panel.ui.resize.is_none());
}

#[test]
fn table_clips_long_cell_and_header_text_to_column_widths() {
    let mut panel = fixed(|| {
        Widget::Table(Table {
            key: TABLE,
            columns: vec![
                Column {
                    heading: "VeryLongColumnHeading".into(),
                    width: 60.0,
                    sort: Sort::Ascending,
                    sortable: true,
                    resizable: true,
                },
                Column::new("B", 80.0),
            ],
            rows: &[["VeryLongCellContentHere", "Right"]],
            selected: None,
            shown: 2,
            label: "Clipped".into(),
            on_select: Some(Handler::new(Message::Selected)),
            on_sort: Some(Handler::new(Message::Sorted)),
            on_resize: Some(Handler::new(|(c, w)| Message::Resized(c, w))),
        })
    });
    let frame = panel.view();
    let clips: Vec<Rect> = flat(&frame.commands)
        .into_iter()
        .filter_map(|cmd| {
            if let Command::Clip { rect, .. } = cmd {
                Some(*rect)
            } else {
                None
            }
        })
        .collect();
    // Header cell 0 clip leaves room for 8px pad each side + 4px gap + 8px chevron = 32px clip.
    assert!(
        clips.contains(&rect(8.0, 0.0, 32.0, 20.0)),
        "header clip: {clips:?}"
    );
    // Body cell 0 clip sits inside column 0 (width 60 - 16 = 44), never crossing x = 60.
    assert!(
        clips.contains(&rect(8.0, 20.0, 44.0, 20.0)),
        "body cell 0 clip: {clips:?}"
    );
    assert!(
        clips.contains(&rect(68.0, 20.0, 64.0, 20.0)),
        "body cell 1 clip: {clips:?}"
    );
}

#[test]
fn table_handles_empty_rows_and_zero_columns() {
    let mut empty_rows = watchlist_panel(0);
    let frame = empty_rows.view();
    assert!(!segment_colors(&frame.commands).contains(&Paint::Token(ColorToken::ListRule)));
    assert_eq!(
        empty_rows.inputs(&[press(40.0, 10.0)]),
        [Message::Sorted(0)]
    );
    empty_rows.ui.set_focus(None);
    empty_rows.inputs(&[key(NamedKey::Tab), key(NamedKey::Tab), key(NamedKey::Tab)]);
    assert_eq!(empty_rows.ui.focus(), Some(header_key(0)));

    let mut empty_cols = fixed(|| {
        Widget::Table(Table {
            key: TABLE,
            columns: Vec::new(),
            rows: &[["a"]],
            selected: None,
            shown: 0,
            label: "Empty".into(),
            on_select: Some(Handler::new(Message::Selected)),
            on_sort: None,
            on_resize: None,
        })
    });
    assert!(!empty_cols.input(&wheel(5.0, 5.0, -1.0)).used);
    assert!(
        empty_cols.tree().children[0]
            .rect
            .height
            .total_cmp(&0.0)
            .is_eq()
    );
}

#[test]
fn table_clamps_non_finite_and_negative_column_widths() {
    let mut wild = Panel::new(
        Vec::<Vec<String>>::new(),
        |rows| {
            Widget::Table(Table {
                key: TABLE,
                columns: vec![
                    Column::new("NaN", f32::NAN),
                    Column::new("Neg", -50.0),
                    Column::new("Inf", f32::INFINITY),
                ],
                rows,
                selected: None,
                shown: 2,
                label: "Wild".into(),
                on_select: None,
                on_sort: None,
                on_resize: None,
            })
        },
        |_, _| {},
    );
    wild.area.width = 0.0;
    let tree = wild.tree();
    let headers = &find_node(&tree, TABLE).expect("table").children[0].children;
    let widths: Vec<f32> = headers.iter().map(|h| h.rect.width).collect();
    assert_eq!(widths, [28.0, 28.0, MAX_COLUMN_WIDTH]);
    assert!(wild.tree().children[0].states.disabled);
}

#[test]
fn table_colors_are_theme_tokens_and_respect_custom_roles_and_scroll_reveal() {
    let mut panel = watchlist_panel(10);
    panel.state.selected = Some(1);
    panel.ui.set_roles(Roles {
        text: ColorToken::PaletteText,
        selected_row: ColorToken::PaletteSelectedRow,
        selected_row_text: ColorToken::UpText,
        row_height: Some(LengthToken::PaletteRowHeight),
        ..Roles::default()
    });
    panel
        .lengths
        .set_length(LengthToken::PaletteRowHeight, 30.0);
    panel.input(&moved(100.0, 10.0));
    let frame = panel.view();
    for paint in paints(&frame.commands) {
        assert!(
            matches!(paint, Paint::Token(_) | Paint::Surface(_)),
            "non-theme paint: {paint:?}"
        );
    }
    // Header is 20px, row 1 at 30px height sits at y = 20 + 30 = 50.
    assert_eq!(
        filled(&frame.commands, ColorToken::PaletteSelectedRow),
        [rect(0.0, 50.0, 300.0, 30.0)]
    );

    // Table inside a Scroll reveals focused header on Tab.
    let mut scrolled = fixed(|| {
        Widget::Scroll(Scroll {
            key: Key(90),
            height: 40.0,
            child: Box::new(Widget::column(vec![
                Widget::button(Key(91), "Top", Message::Pressed(1)),
                Widget::button(Key(92), "Mid", Message::Pressed(2)),
                Widget::Table(Table {
                    key: TABLE,
                    columns: vec![Column::new("Col", 100.0)],
                    rows: &[["v"]],
                    selected: None,
                    shown: 1,
                    label: "T".into(),
                    on_select: Some(Handler::new(Message::Selected)),
                    on_sort: Some(Handler::new(Message::Sorted)),
                    on_resize: None,
                }),
            ])),
        })
    });
    scrolled.inputs(&[key(NamedKey::Tab), key(NamedKey::Tab), key(NamedKey::Tab)]);
    assert_eq!(scrolled.ui.focus(), Some(header_key(0)));
    assert!(scrolled.ui.state.scroll(Key(90)) > 0.0);
}

#[test]
fn table_constructor_debug_row_key_hover_and_column_width_helpers() {
    let rows: Vec<[&str; 2]> = vec![["BTC", "100"], ["ETH", "200"]];
    assert!(!rows.is_empty());
    let widget = Widget::table(
        TABLE,
        "Prices",
        vec![Column::new("Sym", 80.0), Column::new("Px", 80.0)],
        &rows,
        Message::Selected,
    );
    let debug = format!("{widget:?}");
    assert!(
        debug.contains("Table") && debug.contains("rows: 2"),
        "{debug}"
    );

    // Hover follows row key when a new row is inserted above.
    let mut panel = watchlist_panel(4);
    panel.input(&moved(20.0, 45.0));
    assert_eq!(
        filled(&panel.view().commands, ColorToken::Hover),
        [rect(0.0, 40.0, 300.0, 20.0)],
        "row 1 (SYM1) hovered"
    );
    panel
        .state
        .rows
        .insert(0, ["NEW".into(), "1.00".into(), "0%".into()]);
    assert_eq!(
        filled(&panel.view().commands, ColorToken::Hover),
        [rect(0.0, 60.0, 300.0, 20.0)],
        "hover followed SYM1 down to row 2"
    );

    // Direct helper edge checks for zero/NaN lengths.
    let mut zero = crate::testing::lengths();
    zero.set_length(LengthToken::MediumSpace, 0.0);
    zero.set_length(LengthToken::TextMd, 0.0);
    let measures = crate::measures::Measures::default();
    let measure = crate::testing::HalfEm::default();
    let ctx = crate::layout::Ctx::new(&zero, &measure, &measures);
    let checks = [
        min_column_width(ctx),
        clamp_column_width(f32::NAN, 0.0),
        clamp_column_width(f32::NEG_INFINITY, 28.0),
        clamp_column_width(f32::INFINITY, 28.0),
    ];
    assert_eq!(
        checks.map(f32::to_bits),
        [1.0_f32, 1.0, 28.0, MAX_COLUMN_WIDTH].map(f32::to_bits)
    );
    // Pointer Left while resizing preserves ResizeLeftRight cursor.
    panel.input(&press(100.0, 10.0));
    let left = panel.input(&pointer(PointerAction::Left, 100.0, 10.0));
    assert_eq!(left.cursor, Cursor::ResizeLeftRight);
    assert!(panel.ui.resize.is_some());
}

fn segments_of(commands: &[Command], token: ColorToken) -> Vec<[Point; 2]> {
    flat(commands)
        .into_iter()
        .filter_map(|cmd| {
            if let Command::Segments { stroke, segments } = cmd
                && stroke.color == Paint::Token(token)
            {
                Some(segments.clone())
            } else {
                None
            }
        })
        .flatten()
        .collect()
}

fn clips_of(commands: &[Command]) -> Vec<Rect> {
    flat(commands)
        .into_iter()
        .filter_map(|cmd| {
            if let Command::Clip { rect, .. } = cmd {
                Some(*rect)
            } else {
                None
            }
        })
        .collect()
}

fn offset_table_panel(row_count: usize) -> Panel<Watchlist> {
    Panel::new(
        Watchlist::new(row_count),
        |state| {
            Widget::column(vec![
                Widget::text("Title"),
                Widget::row(vec![
                    Widget::text("L"),
                    Widget::Table(Table {
                        key: TABLE,
                        columns: state.columns(),
                        rows: state,
                        selected: state.selected,
                        shown: 4,
                        label: "Watchlist".into(),
                        on_select: Some(Handler::new(Message::Selected)),
                        on_sort: Some(Handler::new(Message::Sorted)),
                        on_resize: Some(Handler::new(|(c, w)| Message::Resized(c, w))),
                    }),
                ]),
            ])
        },
        apply_watchlist,
    )
}

#[test]
fn table_exact_geometry_dividers_and_chevrons() {
    let mut panel = offset_table_panel(6);
    // "Title" is 12px tall + 8px gap => table y=20. "L" is 6px + 8px gap => table x=14, width=286.
    panel.state.selected = Some(2);
    panel.state.sort_col = 1;
    panel.state.sort_dir = Sort::Ascending;
    panel.input(&wheel(50.0, 60.0, -1.0));
    let frame = panel.view();
    let clips = clips_of(&frame.commands);
    assert!(
        clips.contains(&rect(14.0, 20.0, 286.0, 20.0)),
        "header clip"
    );
    assert!(clips.contains(&rect(14.0, 40.0, 286.0, 80.0)), "body clip");

    assert_eq!(
        segments_of(&frame.commands, ColorToken::Divider),
        [
            [Point::new(114.0, 20.0), Point::new(114.0, 40.0)],
            [Point::new(194.0, 20.0), Point::new(194.0, 40.0)],
            [Point::new(254.0, 20.0), Point::new(254.0, 40.0)],
        ]
    );
    assert_eq!(
        segments_of(&frame.commands, ColorToken::Border),
        [[Point::new(14.0, 40.0), Point::new(300.0, 40.0)]]
    );
    assert_eq!(
        segments_of(&frame.commands, ColorToken::ListRule)[0],
        [Point::new(14.0, 60.0), Point::new(300.0, 60.0)]
    );
    assert_eq!(
        polylines(&frame.commands),
        [&[
            Point::new(178.0, 32.0),
            Point::new(182.0, 28.0),
            Point::new(186.0, 32.0),
        ][..]]
    );
    panel.state.sort_dir = Sort::Descending;
    let desc = panel.view();
    assert_eq!(
        polylines(&desc.commands),
        [&[
            Point::new(178.0, 28.0),
            Point::new(182.0, 32.0),
            Point::new(186.0, 28.0),
        ][..]]
    );
}

#[test]
fn table_exact_semantic_rects_when_offset_and_scrolled() {
    let mut panel = offset_table_panel(6);
    panel.state.selected = Some(2);
    panel.input(&wheel(50.0, 60.0, -1.0));
    let tree = panel.tree();
    let t = find_node(&tree, TABLE).expect("table");
    assert_eq!(t.children[0].id, TABLE.child(u64::MAX - 2).0);
    assert_eq!(t.children[0].children[0].id, header_key(0).0);
    assert_ne!(header_key(0), TABLE.child(u64::MAX).child(0));
    assert_eq!(t.children[0].rect, rect(14.0, 20.0, 286.0, 20.0));
    assert_eq!(
        t.children[0].children[1].rect,
        rect(114.0, 20.0, 80.0, 20.0)
    );
    assert_eq!(t.children[1].rect, rect(14.0, 40.0, 286.0, 20.0));
    assert_eq!(t.children[2].rect, rect(14.0, 60.0, 286.0, 20.0));
    assert!(!t.children[1].states.selected && t.children[2].states.selected);
    assert_eq!(
        t.children[1].children[1].rect,
        rect(114.0, 40.0, 80.0, 20.0)
    );
}

#[test]
fn table_header_focus_ring_clamps_to_table_and_scrolls_into_view() {
    let mut panel = watchlist_panel(4);
    panel.lengths.set_length(LengthToken::FocusWidth, 2.0);
    // Table sits at (2, 2), width 296: col 1 (102..182) fits completely inside table.
    let header1 = header_key(1);
    panel.ui.set_focus(Some(header1));
    assert_eq!(
        outlined(&panel.view().commands, ColorToken::Focus),
        [rect(100.0, 0.0, 84.0, 24.0)]
    );
    // In a 160px panel, table width is 156: col 1 (102..182) clips at 158 (width 56).
    panel.area.width = 160.0;
    let frame = panel.view();
    assert_eq!(
        outlined(&frame.commands, ColorToken::Focus),
        [rect(100.0, 0.0, 60.0, 24.0)]
    );
    // Completely clipped-off col 1 (strictly past right edge or flush at right == cell.x) emits no ring.
    panel.area.width = 60.0;
    assert!(outlined(&panel.view().commands, ColorToken::Focus).is_empty());
    panel.area.width = 104.0;
    assert!(outlined(&panel.view().commands, ColorToken::Focus).is_empty());

    // Zero viewport with FocusWidth > 0 clamps negative slot width to 0 in clips.
    panel.area.width = 0.0;
    let narrow = panel.view();
    assert!(clips_of(&narrow.commands).contains(&rect(2.0, 2.0, 0.0, 20.0)));

    // Single-column active drag emits Accent divider and no Divider segments.
    let mut one_col = Panel::new(
        100.0_f32,
        |w| {
            Widget::Table(Table {
                key: TABLE,
                columns: vec![Column::new("Only", *w)],
                rows: &[["v"]],
                selected: None,
                shown: 1,
                label: "One".into(),
                on_select: None,
                on_sort: None,
                on_resize: Some(Handler::new(|(c, w)| Message::Resized(c, w))),
            })
        },
        |w, msg| {
            if let Message::Resized(_, next) = msg {
                *w = next;
            }
        },
    );
    one_col.input(&press(100.0, 10.0));
    one_col.input(&moved(120.0, 10.0));
    let dragging = one_col.view();
    assert!(segments_of(&dragging.commands, ColorToken::Divider).is_empty());
    assert_eq!(
        segments_of(&dragging.commands, ColorToken::Accent),
        [[Point::new(120.0, 0.0), Point::new(120.0, 20.0)]]
    );
}

#[test]
fn table_blanket_rows_and_narrow_column_resize_handle() {
    let arr = [["a", "b"], ["c", "d"]];
    assert_eq!(arr.len(), 2);
    assert_eq!((arr.cell(0, 0), arr.cell(1, 1)), ("a".into(), "d".into()));
    let vec_arr = vec![["BTC", "100"], ["ETH", "200"]];
    assert_eq!(
        (vec_arr.cell(0, 0), vec_arr.cell(1, 1)),
        ("BTC".into(), "200".into())
    );
    let vec_vec = vec![
        vec![String::from("X"), String::from("Y")],
        vec![String::from("Z")],
    ];
    assert_eq!(TableRows::len(&vec_vec), 2);
    assert_eq!(
        (vec_vec.cell(0, 1), vec_vec.cell(1, 0)),
        ("Y".into(), "Z".into())
    );

    // Narrow 8px column caps resize half-width to width/4 = 2px so x=5 hits Header(0), not Resize(0).
    let mut tiny_col = watchlist_panel(2);
    tiny_col.lengths.set_length(LengthToken::MediumSpace, 2.0);
    tiny_col.lengths.set_length(LengthToken::TextMd, 4.0);
    tiny_col.state.widths = [8.0, 8.0, 8.0];
    assert_eq!(tiny_col.input(&moved(5.0, 10.0)).cursor, Cursor::Hand);
    assert_eq!(
        tiny_col.input(&moved(6.5, 10.0)).cursor,
        Cursor::ResizeLeftRight
    );
    // Wide col 0 (100px) next to tiny col 1 (8px) caps col 0's right reach to 8/4 = 2px.
    tiny_col.state.widths = [100.0, 8.0, 100.0];
    assert_eq!(
        tiny_col.input(&moved(101.0, 10.0)).cursor,
        Cursor::ResizeLeftRight
    );
    assert_eq!(tiny_col.input(&moved(102.0, 10.0)).cursor, Cursor::Hand);
    assert_eq!(
        tiny_col.inputs(&[press(104.0, 10.0)]),
        [Message::Sorted(1)],
        "tiny column 1 center stays clickable"
    );
    assert_eq!(
        tiny_col.input(&moved(106.5, 10.0)).cursor,
        Cursor::ResizeLeftRight
    );
}

#[test]
fn table_boundary_hits_cursors_and_scroll_clamps() {
    let mut panel = watchlist_panel(5);
    panel.state.resizable[0] = false;
    assert_eq!(
        panel.input(&moved(20.0, 25.0)).cursor,
        Cursor::Hand,
        "selectable row"
    );
    assert_eq!(
        panel.inputs(&[press(20.0, 20.0)]),
        [Message::Selected(0)],
        "y == 20 hits row 0"
    );
    assert_eq!(
        panel.inputs(&[press(100.0, 10.0)]),
        [Message::Sorted(1)],
        "x == 100 hits col 1"
    );
    panel.state.resizable[0] = true;
    assert_eq!(
        panel.input(&moved(104.0, 10.0)).cursor,
        Cursor::Hand,
        "x == right+4 leaves handle"
    );
    assert!(
        panel.input(&wheel(10.0, 40.0, -1.0)).used,
        "5 rows with shown=4 scrolls 20px"
    );
    assert!((panel.ui.state.scroll(TABLE) - 20.0).abs() < 1e-6);
    assert_eq!(
        panel.inputs(&[press(20.0, 25.0)]),
        [Message::Selected(1)],
        "scrolled click"
    );
    assert!(
        !panel.input(&wheel(10.0, 40.0, -10.0)).used,
        "clamped at 20px"
    );

    let mut short = watchlist_panel(1);
    assert_eq!(short.input(&moved(20.0, 45.0)).cursor, Cursor::Arrow);
    assert!(short.inputs(&[press(20.0, 45.0)]).is_empty());
}

#[test]
fn table_sort_only_mode_keeps_readable_text_and_arrow_row_cursor() {
    let mut sort_only = fixed(|| {
        Widget::Table(Table {
            key: TABLE,
            columns: vec![Column::new("A", 100.0)],
            rows: &[["val"]],
            selected: Some(0),
            shown: 2,
            label: "Sort only".into(),
            on_select: None,
            on_sort: Some(Handler::new(Message::Sorted)),
            on_resize: None,
        })
    });
    sort_only
        .lengths
        .set_length(LengthToken::SelectedRowMarkWidth, 0.0);
    assert!(filled(&sort_only.view().commands, ColorToken::SelectedRowMark).is_empty());
    assert!(
        !find_node(&sort_only.tree(), TABLE)
            .expect("t")
            .states
            .disabled
    );
    assert_eq!(sort_only.input(&moved(10.0, 25.0)).cursor, Cursor::Arrow);
    assert!(sort_only.inputs(&[press(10.0, 25.0)]).is_empty());
    assert_eq!(sort_only.ui.focus(), None);
    let sort_texts: Vec<Paint> = flat(&sort_only.view().commands)
        .into_iter()
        .filter_map(|c| match c {
            Command::Text { color, .. } => Some(*color),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect();
    assert!(!sort_texts.contains(&Paint::Token(ColorToken::TextFaint)));
}

#[test]
fn table_with_zero_columns_asks_default_width_and_reads_no_rows() {
    let mut no_cols = Panel::new(
        CountingRows::new(10),
        |rows| {
            Widget::row(vec![Widget::Table(Table {
                key: TABLE,
                columns: Vec::new(),
                rows,
                selected: None,
                shown: 4,
                label: "NoCols".into(),
                on_select: Some(Handler::new(Message::Selected)),
                on_sort: None,
                on_resize: None,
            })])
        },
        |_, _| {},
    );
    no_cols.area.width = 0.0;
    let t_rect = find_node(&no_cols.tree(), TABLE).expect("t").rect;
    assert!(t_rect.width.total_cmp(&144.0).is_eq());
    assert!(no_cols.state.take_rows().is_empty());
    no_cols.area.width = 200.0;
    assert!(!no_cols.input(&wheel(10.0, 10.0, -1.0)).used);
    assert_eq!(no_cols.input(&moved(10.0, 10.0)).cursor, Cursor::Arrow);
}

#[test]
fn table_zero_shown_reads_no_rows_and_cannot_scroll() {
    let mut zero_shown = Panel::new(
        CountingRows::new(10),
        |rows| {
            Widget::Table(Table {
                key: TABLE,
                columns: vec![Column::new("A", 100.0)],
                rows,
                selected: None,
                shown: 0,
                label: "ZeroShown".into(),
                on_select: Some(Handler::new(Message::Selected)),
                on_sort: None,
                on_resize: None,
            })
        },
        |_, _| {},
    );
    zero_shown.ui.state.set_scroll(TABLE, 40.0);
    zero_shown.view();
    assert!(zero_shown.ui.state.scroll(TABLE).total_cmp(&0.0).is_eq());
    assert!(zero_shown.state.take_rows().is_empty());
    assert!(!zero_shown.input(&wheel(10.0, 10.0, -1.0)).used);
    // shown == 0 table body does not take focus and keyboard nav clamps scroll to 0.
    zero_shown.input(&key(NamedKey::Tab));
    assert_eq!(zero_shown.ui.focus(), None);
    assert!(zero_shown.tree().children[0].states.disabled);
    zero_shown.ui.set_focus(Some(TABLE));
    zero_shown.input(&key(NamedKey::End));
    assert!(zero_shown.ui.state.scroll(TABLE).total_cmp(&0.0).is_eq());
}

#[test]
fn table_touch_resize_inside_scroll_and_offset_row_reveal() {
    let mut nested = Panel::new(
        Watchlist::new(10),
        |state| {
            Widget::Scroll(Scroll {
                key: Key(95),
                height: 60.0,
                child: Box::new(Widget::column(vec![
                    Widget::button(Key(96), "Top", Message::Pressed(1)),
                    Widget::Table(Table {
                        key: TABLE,
                        columns: state.columns(),
                        rows: state,
                        selected: state.selected,
                        shown: 4,
                        label: "Nested".into(),
                        on_select: Some(Handler::new(Message::Selected)),
                        on_sort: Some(Handler::new(Message::Sorted)),
                        on_resize: Some(Handler::new(|(c, w)| Message::Resized(c, w))),
                    }),
                ])),
            })
        },
        apply_watchlist,
    );
    // Table sits at y = 28 (20px button + 8px gap), header is 28..48, resize edge at x = 100.
    let resized = nested.inputs(&[
        touch(TouchPhase::Started, 1, 100.0, 35.0),
        touch(TouchPhase::Moved, 1, 130.0, 35.0),
        touch(TouchPhase::Ended, 1, 130.0, 35.0),
    ]);
    assert_eq!(resized, [Message::Resized(0, 130.0)]);
    assert!(nested.ui.state.scroll(Key(95)).total_cmp(&0.0).is_eq());

    // Dragging vertically starting on the header at y=35 scrolls outer Scroll, NOT the table body.
    nested.inputs(&[
        touch(TouchPhase::Started, 2, 40.0, 35.0),
        touch(TouchPhase::Moved, 2, 40.0, 15.0),
        touch(TouchPhase::Ended, 2, 40.0, 15.0),
    ]);
    assert!(nested.ui.state.scroll(TABLE).total_cmp(&0.0).is_eq());
    assert!(nested.ui.state.scroll(Key(95)) > 0.0);

    // Dragging vertically inside the body (y=55 >= 28 + 20) scrolls the table body itself.
    nested.ui.state.set_scroll(Key(95), 0.0);
    nested.inputs(&[
        touch(TouchPhase::Started, 3, 40.0, 55.0),
        touch(TouchPhase::Moved, 3, 40.0, 35.0),
        touch(TouchPhase::Ended, 3, 40.0, 35.0),
    ]);
    assert!((nested.ui.state.scroll(TABLE) - 20.0).abs() < 1e-6);
}

#[test]
fn table_tab_reveal_distinguishes_header_from_body_and_shrinking_rows_clamps_scroll() {
    // Tabbing from button to header scrolls outer Scroll only enough for the 20px header (8px),
    // while Tabbing to the table body scrolls to align its top (28px).
    let mut reveal_scroll = Panel::new(
        Watchlist::new(10),
        |state| {
            Widget::Scroll(Scroll {
                key: Key(95),
                height: 40.0,
                child: Box::new(Widget::column(vec![
                    Widget::button(Key(96), "Top", Message::Pressed(1)),
                    Widget::Table(Table {
                        key: TABLE,
                        columns: vec![Column::new("Only", 100.0)],
                        rows: state,
                        selected: state.selected,
                        shown: 4,
                        label: "Tall".into(),
                        on_select: Some(Handler::new(Message::Selected)),
                        on_sort: Some(Handler::new(Message::Sorted)),
                        on_resize: None,
                    }),
                ])),
            })
        },
        apply_watchlist,
    );
    reveal_scroll.inputs(&[key(NamedKey::Tab), key(NamedKey::Tab)]);
    assert!((reveal_scroll.ui.state.scroll(Key(95)) - 8.0).abs() < 1e-6);
    reveal_scroll.input(&key(NamedKey::Tab));
    assert!((reveal_scroll.ui.state.scroll(Key(95)) - 28.0).abs() < 1e-6);

    // Shrinking rows while scrolled to the bottom re-clamps offset in layout to content - body.
    let mut shrink = watchlist_panel(10);
    shrink.input(&wheel(10.0, 40.0, -20.0));
    assert!((shrink.ui.state.scroll(TABLE) - 120.0).abs() < 1e-6);
    shrink.state.rows.truncate(6);
    shrink.view();
    assert!((shrink.ui.state.scroll(TABLE) - 40.0).abs() < 1e-6);
}
