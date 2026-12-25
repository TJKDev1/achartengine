//! A panel that shows the account of the chart in use, over a view wire (#1147), and orders there.

use achart_core::{LayerScope, SettingsLayer};

use super::*;

/// Two brokers with the same bars, and a ticket that shows what one of them holds.
struct Accounts {
    trade: Trade,
    /// The user's choice of each broker for the ticket, which the app keeps.
    choices: [BrokerChoice; 2],
}

impl Accounts {
    /// The first broker holds five and the second none. The ticket shows neither yet.
    fn new(test: &str) -> Self {
        let settings = Settings::new().with("tries", 1).with("reads", true);
        let mut trade = Trade::unconnected(test, "paper", &settings);
        let host = &mut trade.desk.app.host;
        let second = add_broker(host, "paper");
        let bars = trade.bars.output(0);
        host.graph_mut().connect(bars, second.input(0)).unwrap();
        host.connect_hand_orders(second).unwrap();
        trade.step();
        trade.step();
        trade.app_buys(trade.broker, 5.0);
        trade.step();
        trade.step();
        let host = &trade.desk.app.host;
        let choices = [trade.broker, second]
            .map(|broker| host.choose_broker(trade.ticket.1, broker).unwrap());
        let mut accounts = Self { trade, choices };
        assert_eq!([accounts.held(0), accounts.held(1)], ["holds 5", "holds 0"]);
        assert_eq!(accounts.title(), "holds nothing");
        accounts
    }

    /// Shows broker `at` in the ticket and lets it order there, as an app does before a step.
    fn show(&mut self, at: usize) {
        let choice = &self.choices[at];
        let (from, to) = (choice.broker().output(3), choice.panel().input(0));
        let host = &mut self.trade.desk.app.host;
        host.graph_mut().connect_view(from, to).unwrap();
        host.connect_panel_to_broker(choice).unwrap();
    }

    /// The title of a ticket that shows broker `at`.
    fn held(&self, at: usize) -> String {
        let host = &self.trade.desk.app.host;
        let rows = host.graph().output(self.choices[at].broker().output(3));
        let held = rows.and_then(|rows| match &rows.column("position").unwrap().values {
            ColumnValues::F64(held) => held.last().copied(),
            ColumnValues::I64(_)
            | ColumnValues::Timestamp(_)
            | ColumnValues::Str(_)
            | ColumnValues::Bool(_) => panic!("a position is a number"),
        });
        held.map_or_else(|| "holds nothing".into(), |held| format!("holds {held}"))
    }

    fn title(&mut self) -> String {
        let (window, panel) = self.trade.ticket;
        self.trade.desk.app.draw(window);
        let title = self.trade.desk.app.host.panel_title(panel);
        title.unwrap().to_owned()
    }

    /// Steps without the app's part before it, and checks that the ticket shows broker `at`.
    #[track_caller]
    fn step_showing(&mut self, at: usize) {
        self.trade.step();
        assert_eq!(self.title(), self.held(at));
    }

    /// An edit of the user's that has nothing to do with the accounts.
    fn edit(&mut self, value: u8) {
        let layer = SettingsLayer {
            scope: LayerScope::Workspace,
            version: 1,
            values: vec![value],
        };
        let graph = self.trade.desk.app.host.graph_mut();
        graph.set_layer(vec![1], layer).unwrap();
    }

    fn undo(&mut self) {
        assert!(self.trade.desk.app.host.undo().unwrap().is_step());
    }

    fn redo(&mut self) {
        assert!(self.trade.desk.app.host.redo().unwrap().is_step());
    }
}

#[test]
fn six_hundred_changes_of_the_chart_leave_the_users_steps() {
    let mut accounts = Accounts::new("view-changes");
    accounts.edit(1);
    accounts.edit(2);
    accounts.undo();
    let saved = accounts.trade.desk.app.host.graph().save();
    let revision = accounts.trade.desk.app.host.graph().revision();
    for turn in 0..600 {
        accounts.show(turn % 2);
        accounts.step_showing(turn % 2);
    }
    let graph = accounts.trade.desk.app.host.graph();
    assert_eq!((graph.save(), graph.revision()), (saved, revision));

    let edited = |accounts: &Accounts| {
        let layer = accounts.trade.desk.app.host.graph().layer(&[1]);
        layer.map(|layer| layer.values[0])
    };
    accounts.redo();
    assert_eq!(edited(&accounts), Some(2));
    accounts.step_showing(1);
    accounts.show(0);
    for value in [Some(1), None] {
        accounts.undo();
        assert_eq!(edited(&accounts), value);
        accounts.step_showing(0);
    }
}

#[test]
fn a_step_after_an_undo_shows_the_account_connected_last() {
    let mut accounts = Accounts::new("view-undo");
    accounts.show(0);
    accounts.step_showing(0);
    let second = accounts.choices[1].broker();
    accounts.trade.desk.app.host.restart(second).unwrap();
    accounts.trade.step();
    accounts.show(1);
    accounts.step_showing(1);
    // Both build the broker again. The first step after it comes from the network, without the app.
    for walk in [Accounts::undo, Accounts::redo] {
        walk(&mut accounts);
        accounts.step_showing(1);
        accounts.show(1);
        accounts.step_showing(1);
        assert_ne!(accounts.title(), accounts.held(0));
    }
}

#[test]
fn a_panel_orders_at_the_account_it_shows() {
    let mut accounts = Accounts::new("view-orders");
    for at in [1, 0, 1, 0] {
        accounts.show(at);
        accounts.step_showing(at);
        accounts.trade.key("b");
        let order = accounts.trade.take_one();
        assert_eq!(order.broker, accounts.choices[at].broker());
        assert_ne!(accounts.held(0), accounts.held(1), "so the title tells");
        accounts.step_showing(at);
    }
    accounts.trade.step();
    let held = [accounts.held(0), accounts.held(1)];
    assert_eq!(held, ["holds 7", "holds 2"], "each got its two orders");
}

#[test]
fn a_reload_of_the_broker_or_the_panel_keeps_what_it_shows() {
    let mut accounts = Accounts::new("view-reload");
    accounts.show(0);
    accounts.step_showing(0);
    for (plugin, package) in [
        ("test.broker", "achart-test-plugin-broker"),
        (TICKET, "achart-test-plugin-ticket"),
    ] {
        reload(&mut accounts.trade, plugin, package);
        accounts.step_showing(0);
        accounts.step_showing(0);
        assert_ne!(accounts.title(), "holds nothing", "{plugin}");
    }
}

#[test]
fn an_undo_that_changes_what_a_panel_shows_ends_its_connection() {
    let mut accounts = Accounts::new("view-undo-orders");
    let panel = accounts.trade.ticket.1;
    let first = accounts.choices[0].broker();
    // The user wired the first account into the ticket and took the wire away again.
    let graph = accounts.trade.desk.app.host.graph_mut();
    graph.connect(first.output(3), panel.input(0)).unwrap();
    graph.disconnect(panel.input(0)).unwrap();
    accounts.show(1);
    accounts.step_showing(1);
    let host = &accounts.trade.desk.app.host;
    assert_eq!(host.panel_broker(panel), Some(accounts.choices[1].broker()));

    // A press before the undo is over too, though the app hasn't carried it out.
    accounts.trade.key("b");
    accounts.undo();
    assert_eq!(accounts.trade.take(), []);
    accounts.step_showing(0);
    assert_eq!(accounts.title(), "holds 5");
    assert_eq!(accounts.trade.desk.app.host.panel_broker(panel), None);
    accounts.trade.is_refused(OrderRefusal::NotConnected);
    accounts.trade.step();
    assert_eq!([accounts.held(0), accounts.held(1)], ["holds 5", "holds 0"]);
}

#[test]
fn a_view_wire_that_moves_ends_the_connection_until_the_app_makes_it_again() {
    let mut accounts = Accounts::new("view-moves");
    let panel = accounts.trade.ticket.1;
    accounts.show(1);
    accounts.step_showing(1);
    let request = accounts.trade.requests("b");
    let shown = accounts.choices[1].broker();
    let other = accounts.choices[0].broker();
    let host = &mut accounts.trade.desk.app.host;
    let input = panel.input(0);
    host.graph_mut()
        .connect_view(other.output(3), input)
        .unwrap();
    assert_eq!(host.panel_broker(panel), None);
    accounts.trade.is_refused(OrderRefusal::NotConnected);
    let ended = HandOrderState::NotSent(HandOrderError::PanelDisconnected);
    assert_eq!(accounts.trade.state(request), Some(ended));

    let host = &mut accounts.trade.desk.app.host;
    let choice = &accounts.choices[0];
    assert_eq!(host.connect_panel_to_broker(choice), Ok(true));
    assert_eq!(host.connect_panel_to_broker(choice), Ok(false), "it stays");
    assert!(host.graph_mut().disconnect_view(input).is_some());
    assert_eq!(host.connect_panel_to_broker(choice), Ok(true), "a new one");
    // In the other order, the wire ends what was just connected.
    host.graph_mut()
        .connect_view(shown.output(3), input)
        .unwrap();
    assert_eq!(host.panel_broker(panel), None);
}
