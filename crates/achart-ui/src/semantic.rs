//! The semantic tree of a laid-out widget tree, for screen readers (#132).
//!
//! Each widget with a key becomes a node whose id is its key, so a screen reader follows it
//! from one frame to the next. Text, rows, columns and grids have no key, so their ids are
//! derived from their parent's id and their place in it, and a list's rows from their row keys.
//! The panel itself is the root, with id 0, which no widget's key may be. Fills and dividers
//! mean nothing to a screen reader and have no node. An open dropdown holds a menu of its
//! options, where the popover shows them.

use alloc::format;
use alloc::string::String;
#[cfg(feature = "row-parts")]
use alloc::vec::Vec;

use achart_draw::Rect;
use achart_draw::semantic::{Node, Role};

use crate::draw::{Look, menu_item_height, menu_popover_rect, popover_rect, popover_rows};
use crate::layout::{Ctx, Laid, Part, float};
use crate::number;
use crate::ui::{Area, MenuAnchor, Open};
use crate::widget::{Choices, List, MenuItem, MenuTrigger, NumberField, Table, Widget};
#[cfg(feature = "row-parts")]
use crate::widget::{RowEnd, RowParts};
use crate::{ButtonKind, Key};

/// The id of the node for the panel as a whole.
const ROOT: u64 = 0;

/// The tree for `laid`: a group the size of the panel holding the widgets' nodes. An open
/// popover can lie outside this group when popover bounds allow it.
pub(crate) fn semantic<M>(
    ctx: Ctx<'_>,
    look: &Look,
    laid: &Laid<'_, M>,
    (area, bounds): (Area, Rect),
) -> Node {
    let rect = Rect {
        x: 0.0,
        y: 0.0,
        width: area.width,
        height: area.height,
    };
    let mut root = Node::new(ROOT, Role::Group, "", rect);
    let walk = Walk { ctx, look, bounds };
    root.children = walk.node(laid, Key(ROOT), 0).into_iter().collect();
    root
}

/// What building the tree reads besides each laid widget.
struct Walk<'a, 'c> {
    ctx: Ctx<'c>,
    look: &'a Look,
    /// Where a popover may open: the `Ui`'s area, or the bounds
    /// [`Ui::set_popover_bounds`](crate::Ui::set_popover_bounds) gave.
    bounds: Rect,
}

impl Walk<'_, '_> {
    /// The node for `laid`, the `index`th widget in `parent`, or `None` for a fill or a divider.
    fn node<M>(&self, laid: &Laid<'_, M>, parent: Key, index: u64) -> Option<Node> {
        let id = laid.widget.key().unwrap_or_else(|| parent.child(index));
        let mut node = node(self.ctx, self.look, laid, id)?;
        node.states.focused = self.look.focused(id);
        for (i, child) in (0_u64..).zip(&laid.children) {
            node.children.extend(self.node(child, id, i));
        }
        if let Some(open) = self.look.open.filter(|open| open.key() == id) {
            node.states.expanded = true;
            node.children.extend(self.popover_menu(laid, id, open));
        }
        Some(node)
    }

    /// The open dropdown or menu as a semantic `Role::Menu` where its popover shows.
    fn popover_menu<M>(&self, laid: &Laid<'_, M>, id: Key, open: Open) -> Option<Node> {
        match open {
            Open::Dropdown { .. } => self.dropdown_menu(laid, id),
            Open::Menu {
                anchor, highlight, ..
            } => self.action_menu(laid, id, anchor, highlight),
        }
    }

    /// The open dropdown's options as a menu where the popover shows them.
    fn dropdown_menu<M>(&self, laid: &Laid<'_, M>, id: Key) -> Option<Node> {
        let Widget::Dropdown(choices) = laid.widget else {
            return None;
        };
        let count = choices.options.len();
        let rect = popover_rect(self.ctx, laid.rect, count, self.bounds);
        let menu_id = id.child(u64::MAX);
        let mut menu = Node::new(menu_id.0, Role::Menu, choices.label.as_ref(), rect);
        let row = self.ctx.line_box();
        let rows = popover_rows(self.ctx, rect);
        for (i, option) in (0_u64..).zip(&choices.options) {
            let item_rect = Rect {
                y: rows.y + row * float(menu.children.len()),
                height: row,
                ..rows
            };
            let mut item = Node::new(
                menu_id.child(i).0,
                Role::MenuItem,
                option.as_ref(),
                item_rect,
            );
            item.states.selected = usize::try_from(i).is_ok_and(|i| i == choices.selected);
            menu.children.push(item);
        }
        Some(menu)
    }

    /// The open action menu as a `Role::Menu` with a `Role::MenuItem` for each action.
    fn action_menu<M>(
        &self,
        laid: &Laid<'_, M>,
        id: Key,
        anchor: MenuAnchor,
        highlight: Option<usize>,
    ) -> Option<Node> {
        let Widget::Menu(menu) = laid.widget else {
            return None;
        };
        let rect = menu_popover_rect(self.ctx, menu, laid.rect, anchor, self.bounds)?;
        let menu_id = id.child(u64::MAX);
        let mut node = Node::new(menu_id.0, Role::Menu, menu.label.as_ref(), rect);
        let rows = popover_rows(self.ctx, rect);
        let mut y = rows.y;
        for (i, item) in menu.items.iter().enumerate() {
            let height = menu_item_height(self.ctx, item);
            if let MenuItem::Action(action) = item {
                let item_rect = Rect { y, height, ..rows };
                let mut entry = Node::new(
                    menu_id.child(i as u64).0,
                    Role::MenuItem,
                    action.label.as_ref(),
                    item_rect,
                );
                entry.value = String::from(action.shortcut.as_ref());
                entry.states.disabled = action.on_select.is_none();
                entry.states.focused = highlight == Some(i);
                node.children.push(entry);
            }
            y += height;
        }
        Some(node)
    }
}

fn node<M>(ctx: Ctx<'_>, look: &Look, laid: &Laid<'_, M>, id: Key) -> Option<Node> {
    let rect = laid.rect;
    let new = |role: Role, name: &str| Node::new(id.0, role, name, rect);
    let mut node = match laid.widget {
        Widget::Text(text) => new(Role::Text, &text.content),
        #[cfg(feature = "row-parts")]
        Widget::KeyHint(hint) => {
            let keys: Vec<&str> = hint.keys.iter().map(AsRef::as_ref).collect();
            new(Role::Text, &format!("{} {}", keys.join(" "), hint.label))
        }
        Widget::Button(button) => button_node(id, rect, button),
        #[cfg(feature = "button-shortcuts")]
        Widget::ButtonWithShortcut(button, shortcut) => {
            let mut node = button_node(id, rect, button);
            node.value = String::from(shortcut.as_ref());
            node
        }
        Widget::Swatch(swatch) => new(Role::Button, &swatch.label),
        #[cfg(feature = "decorations")]
        Widget::SwatchField(field) => opener_node(id, rect, &field.label, &field.name),
        #[cfg(feature = "decorations")]
        Widget::Dot(dot) => new(Role::Button, &dot.label),
        #[cfg(feature = "decorations")]
        Widget::SwatchTile(tile) => tile_node(id, rect, tile),
        Widget::Checkbox(checkbox) => {
            let mut node = new(Role::Checkbox, &checkbox.label);
            node.states.checked = Some(checkbox.checked);
            node
        }
        Widget::TextField(field) => {
            let mut node = new(Role::TextField, &field.label);
            node.value = String::from(field.text.as_ref());
            node
        }
        Widget::NumberField(field) => {
            let mut node = new(Role::TextField, &field.label);
            node.value = number_value(field);
            node
        }
        Widget::Segmented(choices) => {
            let Part::Options(widths) = &laid.part else {
                return None;
            };
            options(new(Role::RadioGroup, &choices.label), choices, rect, widths)
        }
        Widget::Dropdown(choices) => {
            let chosen = choices.options.get(choices.selected);
            opener_node(id, rect, &choices.label, chosen.map_or("", |chosen| chosen))
        }
        Widget::List(list) => rows(new(Role::List, &list.label), list, laid, ctx.row_height()),
        Widget::Table(table) => table_node(ctx, look, table, laid),
        Widget::Menu(menu) => match &menu.trigger {
            MenuTrigger::Button { .. } => new(Role::Button, &menu.label),
            MenuTrigger::Context(_) => new(Role::Group, &menu.label),
        },
        Widget::Scroll(_) => new(Role::ScrollArea, ""),
        Widget::Stack(_) | Widget::Grid(_) => new(Role::Group, ""),
        // An icon is drawn beside text or inside a control that names it.
        Widget::Icon(_) | Widget::Fill | Widget::Divider => return None,
    };
    node.states.disabled = takes_input(laid.widget) && !can_interact(laid.widget);
    Some(node)
}

#[cfg(feature = "decorations")]
fn tile_node<M>(id: Key, rect: Rect, tile: &crate::SwatchTile<'_, M>) -> Node {
    let mut node = Node::new(id.0, Role::Button, tile.name.as_ref(), rect);
    node.states.selected = tile.tick.is_some();
    node
}

/// A button called `label` that shows `value` and opens something to change it.
fn opener_node(id: Key, rect: Rect, label: &str, value: &str) -> Node {
    let mut node = Node::new(id.0, Role::Button, label, rect);
    node.value = String::from(value);
    node
}

fn button_node<M>(id: Key, rect: Rect, button: &crate::Button<'_, M>) -> Node {
    let mut node = Node::new(id.0, Role::Button, button.label.as_ref(), rect);
    node.states.checked = pressed(button.kind);
    node
}

/// A button's checked state: `Some(true)` for a toggle that is pressed, `Some(false)` for one
/// that isn't, and `None` for a button that isn't a toggle.
const fn pressed(kind: ButtonKind) -> Option<bool> {
    match kind {
        #[cfg(feature = "decorations")]
        ButtonKind::Danger
        | ButtonKind::Link
        | ButtonKind::StrongQuiet
        | ButtonKind::Name
        | ButtonKind::DimName => None,
        ButtonKind::On => Some(true),
        ButtonKind::Off => Some(false),
        ButtonKind::Primary
        | ButtonKind::Secondary
        | ButtonKind::Quiet
        | ButtonKind::Destructive => None,
    }
}

/// Whether `widget` can receive user interaction: keyboard focus or table column resizing.
fn can_interact<M>(widget: &Widget<'_, M>) -> bool {
    widget.takes_focus() || matches!(widget, Widget::Table(table) if table.has_resizable_columns())
}

/// Whether `widget` is a control, which a screen reader reports as disabled when it can't be
/// used.
fn takes_input<M>(widget: &Widget<'_, M>) -> bool {
    match widget {
        #[cfg(feature = "button-shortcuts")]
        Widget::ButtonWithShortcut(..) => true,
        #[cfg(feature = "decorations")]
        Widget::SwatchField(_) | Widget::Dot(_) | Widget::SwatchTile(_) => true,
        Widget::Button(_)
        | Widget::Checkbox(_)
        | Widget::TextField(_)
        | Widget::NumberField(_)
        | Widget::Segmented(_)
        | Widget::Dropdown(_)
        | Widget::Swatch(_)
        | Widget::List(_)
        | Widget::Table(_) => true,
        Widget::Menu(menu) => matches!(menu.trigger, MenuTrigger::Button { .. }),
        Widget::Text(_)
        | Widget::Icon(_)
        | Widget::Scroll(_)
        | Widget::Stack(_)
        | Widget::Grid(_)
        | Widget::Fill
        | Widget::Divider => false,
        #[cfg(feature = "row-parts")]
        Widget::KeyHint(_) => false,
    }
}

/// A number field's value as it shows, with its unit.
fn number_value<M>(field: &NumberField<'_, M>) -> String {
    let value = number::format(field.value, field.step);
    if field.unit.is_empty() {
        value
    } else {
        format!("{value} {}", field.unit)
    }
}

/// A list's node with a node for each row it shows, by its row key.
fn rows<M>(mut node: Node, list: &List<'_, M>, laid: &Laid<'_, M>, row: f32) -> Node {
    let Part::Rows { first, offset } = laid.part else {
        return node;
    };
    let rect = laid.rect;
    for i in list.shown_rows(first) {
        let row_rect = Rect {
            y: rect.y + row * float(i) - offset,
            height: row,
            ..rect
        };
        let content = list.rows.row(i);
        let mut row_node = Node::new(list.row_key(i).0, Role::Row, content.as_ref(), row_rect);
        // A plain row, without the row grid, has nothing after its name to read.
        #[cfg(feature = "row-parts")]
        {
            let parts = list.rows.parts(i);
            row_node.value = row_value(&parts, list.selected == Some(i));
            // A row ending in a dot or a switch is a toggle, on or off as the first of them is.
            row_node.states.checked = parts.end.iter().find_map(|part| match part {
                RowEnd::Dot(on) | RowEnd::Switch(on) => Some(*on),
                RowEnd::Text(_) | RowEnd::Selected(_) | RowEnd::Keys(_) | RowEnd::Change { .. } => {
                    None
                }
            });
        }
        row_node.states.selected = list.selected == Some(i);
        row_node.states.disabled = list.on_select.is_none();
        node.children.push(row_node);
    }
    node
}

/// What a screen reader reads after a row's name: its hint, the alias that found it, and the
/// text at its end, keys joined with `+`, as the row shows them.
#[cfg(feature = "row-parts")]
fn row_value(parts: &RowParts<'_>, selected: bool) -> String {
    let mut said: Vec<String> = Vec::new();
    if !parts.hint.is_empty() {
        said.push(parts.hint.as_ref().into());
    }
    if !parts.why.is_empty() {
        said.push(format!("alias {}", parts.why));
    }
    for part in &parts.end {
        match part {
            RowEnd::Text(text) | RowEnd::Change { text, .. } => said.push(text.as_ref().into()),
            RowEnd::Selected(text) => {
                if selected {
                    said.push(text.as_ref().into());
                }
            }
            RowEnd::Keys(keys) => {
                let keys: Vec<&str> = keys.iter().map(AsRef::as_ref).collect();
                said.push(keys.join("+"));
            }
            // Read out too, since not every screen reader says a row is checked.
            RowEnd::Switch(on) => said.push(String::from(if *on { "on" } else { "off" })),
            RowEnd::Dot(_) => {}
        }
    }
    said.join(", ")
}

/// A table's node with its header row (`Role::ColumnHeader` cells carrying `Sort`) and visible
/// body rows (`Role::Cell` children).
fn table_node<M>(ctx: Ctx<'_>, look: &Look, table: &Table<'_, M>, laid: &Laid<'_, M>) -> Node {
    let mut node = Node::new(table.key.0, Role::Table, table.label.as_ref(), laid.rect);
    let Part::Table {
        widths,
        header_height,
        first,
        offset,
    } = &laid.part
    else {
        return node;
    };
    if !widths.is_empty() {
        node.children.push(table_header_row(
            look,
            table,
            laid.rect,
            widths,
            *header_height,
        ));
    }
    let row_h = ctx.row_height();
    let body_y = laid.rect.y + *header_height;
    for i in table.shown_rows(*first) {
        let row_rect = Rect {
            y: body_y + row_h * float(i) - *offset,
            height: row_h,
            ..laid.rect
        };
        node.children
            .push(table_body_row(table, i, row_rect, widths));
    }
    node
}

fn table_header_row<M>(
    look: &Look,
    table: &Table<'_, M>,
    table_rect: Rect,
    widths: &[f32],
    header_height: f32,
) -> Node {
    let header_rect = Rect {
        height: header_height,
        ..table_rect
    };
    let mut header_row = Node::new(table.header_row_key().0, Role::Row, "", header_rect);
    let mut x = table_rect.x;
    for (column, (col, &col_w)) in table.columns.iter().zip(widths).enumerate() {
        let cell_rect = Rect {
            x,
            y: header_rect.y,
            width: col_w,
            height: header_height,
        };
        let key = table.header_key(column);
        let mut header = Node::new(key.0, Role::ColumnHeader, col.heading.as_ref(), cell_rect);
        header.states.sort = col.sort;
        header.states.focused = look.focused(key);
        header.states.disabled = !table.column_sortable(column);
        header_row.children.push(header);
        x += col_w;
    }
    header_row
}

fn table_body_row<M>(table: &Table<'_, M>, index: usize, row_rect: Rect, widths: &[f32]) -> Node {
    let row_key = table.row_key(index);
    let mut row_node = Node::new(row_key.0, Role::Row, "", row_rect);
    row_node.states.selected = table.selected == Some(index);
    row_node.states.disabled = table.on_select.is_none();
    let mut x = row_rect.x;
    for (column, (col, &col_w)) in table.columns.iter().zip(widths).enumerate() {
        let cell_rect = Rect {
            x,
            y: row_rect.y,
            width: col_w,
            height: row_rect.height,
        };
        let mut cell = Node::new(
            row_key.child(column as u64).0,
            Role::Cell,
            col.heading.as_ref(),
            cell_rect,
        );
        cell.value = String::from(table.rows.cell(index, column).as_ref());
        row_node.children.push(cell);
        x += col_w;
    }
    row_node
}

/// A segmented control's node with a radio node for each option.
fn options<M>(mut group: Node, choices: &Choices<'_, M>, rect: Rect, widths: &[f32]) -> Node {
    group.states.disabled = choices.on_select.is_none();
    let mut x = rect.x;
    for (i, (option, &width)) in (0_u64..).zip(choices.options.iter().zip(widths)) {
        let option_rect = Rect { x, width, ..rect };
        x += width;
        let mut radio = Node::new(
            Key(group.id).child(i).0,
            Role::Radio,
            option.as_ref(),
            option_rect,
        );
        radio.states.selected = usize::try_from(i).is_ok_and(|i| i == choices.selected);
        radio.states.disabled = group.states.disabled;
        group.children.push(radio);
    }
    group
}
