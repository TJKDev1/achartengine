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

use achart_draw::Rect;
use achart_draw::semantic::{Node, Role};

use crate::Key;
use crate::draw::{Look, popover_rect};
use crate::layout::{Ctx, Laid, Part, float};
use crate::number;
use crate::ui::Area;
use crate::widget::{Choices, List, NumberField, Widget};

/// The id of the node for the panel as a whole.
const ROOT: u64 = 0;

/// The tree for `laid`: a group the size of the panel holding the widgets' nodes.
pub(crate) fn semantic<M>(ctx: Ctx<'_>, look: &Look, laid: &Laid<'_, M>, area: Area) -> Node {
    let rect = Rect {
        x: 0.0,
        y: 0.0,
        width: area.width,
        height: area.height,
    };
    let mut root = Node::new(ROOT, Role::Group, "", rect);
    let walk = Walk { ctx, look, area };
    root.children = walk.node(laid, Key(ROOT), 0).into_iter().collect();
    root
}

/// What building the tree reads besides each laid widget.
struct Walk<'a, 'c> {
    ctx: Ctx<'c>,
    look: &'a Look,
    area: Area,
}

impl Walk<'_, '_> {
    /// The node for `laid`, the `index`th widget in `parent`, or `None` for a fill or a divider.
    fn node<M>(&self, laid: &Laid<'_, M>, parent: Key, index: u64) -> Option<Node> {
        let id = laid.widget.key().unwrap_or_else(|| parent.child(index));
        let mut node = node(laid, id)?;
        node.states.focused = self.look.focused(id);
        if self.look.open.is_some_and(|open| open.key == id) {
            node.states.expanded = true;
            node.children.extend(self.menu(laid, id));
        }
        for (i, child) in (0_u64..).zip(&laid.children) {
            node.children.extend(self.node(child, id, i));
        }
        Some(node)
    }

    /// The open dropdown's options as a menu where the popover shows them.
    fn menu<M>(&self, laid: &Laid<'_, M>, id: Key) -> Option<Node> {
        let Widget::Dropdown(choices) = laid.widget else {
            return None;
        };
        let count = choices.options.len();
        let rect = popover_rect(self.ctx, laid.rect, count, self.area.height);
        let menu_id = id.child(u64::MAX);
        let mut menu = Node::new(menu_id.0, Role::Menu, choices.label.as_ref(), rect);
        let row = self.ctx.control_height();
        for (i, option) in (0_u64..).zip(&choices.options) {
            let item_rect = Rect {
                y: rect.y + row * float(menu.children.len()),
                height: row,
                ..rect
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
}

fn node<M>(laid: &Laid<'_, M>, id: Key) -> Option<Node> {
    let rect = laid.rect;
    let new = |role: Role, name: &str| Node::new(id.0, role, name, rect);
    let mut node = match laid.widget {
        Widget::Text(text) => new(Role::Text, &text.content),
        Widget::Button(button) => new(Role::Button, &button.label),
        Widget::Swatch(swatch) => new(Role::Button, &swatch.label),
        Widget::Checkbox(checkbox) => {
            let mut node = new(Role::Checkbox, &checkbox.label);
            node.states.checked = checkbox.checked;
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
            let mut node = new(Role::Button, &choices.label);
            if let Some(chosen) = choices.options.get(choices.selected) {
                node.value = String::from(chosen.as_ref());
            }
            node
        }
        Widget::List(list) => rows(new(Role::List, &list.label), list, laid),
        Widget::Scroll(_) => new(Role::ScrollArea, ""),
        Widget::Stack(_) | Widget::Grid(_) => new(Role::Group, ""),
        Widget::Fill | Widget::Divider => return None,
    };
    node.states.disabled = takes_input(laid.widget) && !laid.widget.takes_focus();
    Some(node)
}

/// Whether `widget` is a control, which a screen reader reports as disabled when it can't be
/// used.
fn takes_input<M>(widget: &Widget<'_, M>) -> bool {
    match widget {
        Widget::Button(_)
        | Widget::Checkbox(_)
        | Widget::TextField(_)
        | Widget::NumberField(_)
        | Widget::Segmented(_)
        | Widget::Dropdown(_)
        | Widget::Swatch(_)
        | Widget::List(_) => true,
        Widget::Text(_)
        | Widget::Scroll(_)
        | Widget::Stack(_)
        | Widget::Grid(_)
        | Widget::Fill
        | Widget::Divider => false,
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
fn rows<M>(mut node: Node, list: &List<'_, M>, laid: &Laid<'_, M>) -> Node {
    let Part::Rows { first, offset } = laid.part else {
        return node;
    };
    let rect = laid.rect;
    let row = rect.height / float(list.shown.max(1));
    for i in list.shown_rows(first) {
        let row_rect = Rect {
            y: rect.y + row * float(i) - offset,
            height: row,
            ..rect
        };
        let content = list.rows.row(i);
        let mut row_node = Node::new(list.row_key(i).0, Role::Row, content.as_ref(), row_rect);
        row_node.states.selected = list.selected == Some(i);
        row_node.states.disabled = list.on_select.is_none();
        node.children.push(row_node);
    }
    node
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
