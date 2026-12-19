//! The semantic tree: what a panel's controls are, for screen readers (DESIGN §9, ADR 0063).
//!
//! The widget library emits a tree of [`Node`]s beside each draw list, and a frontend passes it
//! to the platform's accessibility interface. The types live in `achart-draw` so the plugin ABI
//! can carry a tree (#132) without depending on the widget library.
//!
//! [`Node`] and [`States`] are `#[non_exhaustive]`, because screen readers know more than these
//! first fields and states, and #132 may add some. Their fields stay public to read and set:
//! outside this crate a node starts from [`Node::new`] and states from `States::default()`.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Rect;

/// One control or group of controls, with the nodes inside it.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Node {
    /// Which control this is, the same from one tree to the next, such as the widget's key. A
    /// screen reader follows focus and changes by it.
    pub id: u64,
    /// What kind of control it is.
    pub role: Role,
    /// What a screen reader calls it, such as a button's label or a column's heading.
    pub name: String,
    /// What it holds, such as a text field's text or a cell's price. Empty if it holds nothing.
    pub value: String,
    /// The states it is in.
    pub states: States,
    /// Where it is, in the pixels of the draw list it came with.
    pub rect: Rect,
    /// The nodes inside it, in reading order.
    pub children: Vec<Self>,
}

impl Node {
    /// A node with no value, no states set and no children.
    #[must_use]
    pub fn new(id: u64, role: Role, name: impl Into<String>, rect: Rect) -> Self {
        Self {
            id,
            role,
            name: name.into(),
            value: String::new(),
            states: States::default(),
            rect,
            children: Vec::new(),
        }
    }
}

/// What kind of control a [`Node`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// A group with no meaning of its own, such as a row or column of a layout.
    Group,
    /// Text that the user reads and can't change.
    Text,
    /// A button.
    Button,
    /// A box the user ticks and unticks.
    Checkbox,
    /// A field the user types text into.
    TextField,
    /// A list of rows.
    List,
    /// A row of a list or of a table.
    Row,
    /// A table of rows and columns.
    Table,
    /// A cell of a table.
    Cell,
    /// A column's heading in a table, whose sort [`States::sort`] gives.
    ColumnHeader,
    /// A group of options, of which one is chosen, such as a segmented control.
    RadioGroup,
    /// One option of a [`RadioGroup`](Self::RadioGroup).
    Radio,
    /// A menu, or a dropdown's list of choices.
    Menu,
    /// An entry of a menu.
    MenuItem,
    /// An area whose content scrolls.
    ScrollArea,
}

/// The states a [`Node`] can be in. Each is off by default, and [`checked`](Self::checked) is
/// `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each state is on or off on its own, as screen readers report them"
)]
pub struct States {
    /// It has keyboard focus.
    pub focused: bool,
    /// It is selected, such as a row in a list or a chosen option.
    pub selected: bool,
    /// Whether it is ticked or on: `Some` for a checkbox, a toggle button, or a row that ends in
    /// a toggle's dot or a switch, and `None` for anything else. A screen reader hears
    /// `Some(false)` as a toggle the user can turn on, and `None` as a plain control, as ARIA
    /// does with `aria-checked` or `aria-pressed` set to false or left out.
    pub checked: Option<bool>,
    /// It is open, such as a dropdown showing its choices.
    pub expanded: bool,
    /// It can't be used now.
    pub disabled: bool,
    /// How a table is sorted by this column, for a column's heading.
    pub sort: Sort,
}

/// How a table is sorted by one column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Sort {
    /// Not by this column.
    #[default]
    None,
    /// Smallest first.
    Ascending,
    /// Largest first.
    Descending,
}

#[cfg(test)]
mod tests {
    use super::{Node, Role, Sort, States};
    use crate::Rect;

    #[test]
    fn a_new_node_holds_nothing_and_has_no_states() {
        let rect = Rect {
            x: 1.0,
            y: 2.0,
            width: 30.0,
            height: 12.0,
        };
        let node = Node::new(7, Role::Button, "Buy", rect);
        assert_eq!(node.id, 7);
        assert_eq!(node.role, Role::Button);
        assert_eq!(node.name, "Buy");
        assert_eq!(node.rect, rect);
        assert!(node.value.is_empty(), "no value");
        assert!(node.children.is_empty(), "no children");
        let states = node.states;
        let set = [
            states.focused,
            states.selected,
            states.expanded,
            states.disabled,
        ];
        assert_eq!(set, [false; 4], "no states");
        assert_eq!(states.checked, None, "nothing to tick");
        assert_eq!(states.sort, Sort::None, "unsorted");
        assert_eq!(states, States::default());
    }
}
