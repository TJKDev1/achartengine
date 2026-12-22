//! A panel's clipboard writes (ADR 0009): taken only during an Input, with the `clipboard`
//! permission and while what the node read allows export, and failed when the clipboard does.

use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::panel::PanelResponse;
use achart_abi::{ErrorKind, HostRequest, HostResponse, Response};
use achart_core::{Context, Licence, LicenceRule, Node, Rng, Timestamp};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::tests::{Fixture, click, handled, n, p, panel_refusal, refusal, view, viewed};
use crate::bus::deliver_all;
use crate::{Bus, Clipboard, Grants, HostServices, Logs, MemoryClipboard};

/// A panel's services, granted `granted` of the `clipboard` permission its manifest asks for,
/// writing to `clipboard`.
fn with_clipboard(granted: &[Permission], clipboard: Rc<RefCell<dyn Clipboard>>) -> HostServices {
    without_clipboard(granted).with_clipboard(clipboard)
}

/// A panel's services, granted `granted` of the `clipboard` permission its manifest asks for,
/// with no clipboard.
fn without_clipboard(granted: &[Permission]) -> HostServices {
    panel_services(&[Permission::Clipboard], granted)
}

fn panel_services(requested: &[Permission], granted: &[Permission]) -> HostServices {
    let manifest = Manifest {
        id: "test.notes".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Panel],
        permissions: requested.to_vec(),
        name: None,
        icon: None,
    };
    HostServices::new(Logs::new(), Grants::new(&manifest, granted))
}

fn copy_call(text: &str) -> Vec<u8> {
    HostRequest::WriteClipboard { text }.encode().unwrap()
}

fn done() -> Vec<u8> {
    HostResponse::Done.encode().unwrap()
}

/// A panel that answers one Input, and the clipboard its services write to.
fn copying(granted: &[Permission]) -> (Fixture, Rc<RefCell<MemoryClipboard>>) {
    let clipboard = Rc::new(RefCell::new(MemoryClipboard::default()));
    let services = with_clipboard(granted, Rc::<RefCell<MemoryClipboard>>::clone(&clipboard));
    let fixture = Fixture::with_services(services, &[p(&PanelResponse::Handled(handled()))], 20);
    fixture.calls(vec![vec![copy_call("ab")]]);
    (fixture, clipboard)
}

#[test]
fn an_input_writes_the_clipboard_with_the_permission() {
    let (mut fixture, clipboard) = copying(&[Permission::Clipboard]);
    assert_eq!(fixture.panel.input(click()), Ok(handled()));
    assert_eq!(fixture.host_answers(), [done()]);
    assert_eq!(clipboard.borrow().text.as_deref(), Some("ab"));
}

#[test]
fn without_the_permission_a_write_is_denied() {
    let (mut fixture, clipboard) = copying(&[]);
    assert_eq!(fixture.panel.input(click()), Ok(handled()));
    assert_eq!(
        fixture.host_answers(),
        [refusal(
            ErrorKind::Denied,
            "the plugin wasn't granted the clipboard permission"
        )]
    );
    assert_eq!(clipboard.borrow().text, None, "the clipboard holds nothing");
}

#[test]
fn a_write_outside_an_input_is_denied_whatever_the_grants() {
    let clipboard = Rc::new(RefCell::new(MemoryClipboard::default()));
    let services = with_clipboard(
        &[Permission::Clipboard],
        Rc::<RefCell<MemoryClipboard>>::clone(&clipboard),
    );
    let changes = Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(1),
        update_again: false,
    };
    let mut fixture = Fixture::with_services(
        services,
        &[n(&changes), p(&PanelResponse::Viewed(viewed()))],
        20,
    );
    fixture.calls(vec![vec![copy_call("update")], vec![copy_call("view")]]);
    assert!(fixture.update().is_ok());
    assert_eq!(
        fixture.host_answers(),
        [refusal(
            ErrorKind::Denied,
            "the host writes the clipboard only while a panel handles an Input"
        )],
        "during an Update"
    );
    assert_eq!(fixture.panel.view(view()), Ok(viewed()));
    assert_eq!(fixture.host_answers(), [panel_refusal()], "during a View");
    assert_eq!(clipboard.borrow().text, None, "the clipboard holds nothing");
}

/// A clipboard the platform won't let the app write.
struct Locked;

impl Clipboard for Locked {
    fn read_text(&mut self) -> Result<Option<String>, String> {
        Err("locked".into())
    }

    fn write_text(&mut self, _text: &str) -> Result<(), String> {
        Err("locked".into())
    }
}

#[test]
fn a_write_fails_without_a_clipboard_or_when_the_platforms_fails() {
    let granted = [Permission::Clipboard];
    let mut locked = Fixture::with_services(
        with_clipboard(&granted, Rc::new(RefCell::new(Locked))),
        &[p(&PanelResponse::Handled(handled()))],
        20,
    );
    locked.calls(vec![vec![copy_call("ab")]]);
    assert_eq!(locked.panel.input(click()), Ok(handled()));
    assert_eq!(
        locked.host_answers(),
        [refusal(
            ErrorKind::Failed,
            "the clipboard couldn't be written: locked"
        )]
    );
    let mut none = Fixture::with_services(
        without_clipboard(&granted),
        &[p(&PanelResponse::Handled(handled()))],
        20,
    );
    none.calls(vec![vec![copy_call("ab")]]);
    assert_eq!(none.panel.input(click()), Ok(handled()));
    assert_eq!(
        none.host_answers(),
        [refusal(
            ErrorKind::Failed,
            "the app gives plugins no clipboard"
        )]
    );
}

const NO_EXPORT: Licence = Licence {
    export: LicenceRule::Forbidden,
    redistribute: LicenceRule::Allowed,
};

fn copying_after_update(licence: Licence) -> (Fixture, Rc<RefCell<MemoryClipboard>>) {
    let clipboard = Rc::new(RefCell::new(MemoryClipboard::default()));
    let services = with_clipboard(
        &[Permission::Clipboard],
        Rc::<RefCell<MemoryClipboard>>::clone(&clipboard),
    );
    let mut fixture = updating_panel(services);
    update_with_licence(&mut fixture, licence);
    fixture.calls(vec![vec![copy_call("ab")]]);
    (fixture, clipboard)
}

fn updating_panel(services: HostServices) -> Fixture {
    let changes = Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(1),
        update_again: false,
    };
    Fixture::with_services(
        services,
        &[n(&changes), p(&PanelResponse::Handled(handled()))],
        20,
    )
}

fn update_with_licence(fixture: &mut Fixture, licence: Licence) {
    let mut rng = Rng::new(1);
    let mut context = Context::new(Timestamp(7), &mut rng, false).with_read_licence(licence);
    assert!(fixture.node.update(&mut context, &[]).is_ok());
}

#[test]
fn a_write_is_allowed_when_only_redistribution_is_forbidden() {
    let (mut fixture, clipboard) = copying_after_update(Licence {
        export: LicenceRule::Allowed,
        redistribute: LicenceRule::Forbidden,
    });
    assert_eq!(fixture.panel.input(click()), Ok(handled()));
    assert_eq!(fixture.host_answers(), [done()]);
    assert_eq!(clipboard.borrow().text.as_deref(), Some("ab"));
}

#[test]
fn a_write_is_denied_while_what_the_node_read_forbids_export() {
    let (mut fixture, clipboard) = copying_after_update(NO_EXPORT);
    assert_export_denied(&mut fixture, &clipboard);
}

#[test]
fn a_write_is_denied_after_receiving_a_bus_message_that_forbids_export() {
    let bus = Bus::new();
    let permissions = [
        Permission::Clipboard,
        Permission::Bus {
            publish: Vec::new(),
            subscribe: vec!["feed".into()],
        },
    ];
    let clipboard = Rc::new(RefCell::new(MemoryClipboard::default()));
    let services = panel_services(&permissions, &permissions)
        .with_bus(bus.clone())
        .with_clipboard(Rc::<RefCell<MemoryClipboard>>::clone(&clipboard));
    let mut fixture = updating_panel(services);
    let subscribe = HostRequest::Subscribe { topic: "feed" }.encode().unwrap();
    fixture.calls(vec![vec![subscribe], vec![copy_call("ab")]]);
    update_with_licence(&mut fixture, Licence::default());
    assert_eq!(
        fixture.host_answers(),
        [HostResponse::Pending { id: 0 }.encode().unwrap()]
    );

    bus.publish_under("feed", b"ab".to_vec(), NO_EXPORT)
        .unwrap();
    deliver_all(&bus);
    assert_export_denied(&mut fixture, &clipboard);
}

fn assert_export_denied(fixture: &mut Fixture, clipboard: &RefCell<MemoryClipboard>) {
    assert_eq!(fixture.panel.input(click()), Ok(handled()));
    assert_eq!(
        fixture.host_answers(),
        [refusal(
            ErrorKind::Denied,
            "the node has read rows whose licence forbids saving them on the machine"
        )]
    );
    assert_eq!(clipboard.borrow().text, None, "the clipboard holds nothing");
}

#[test]
fn a_write_is_denied_after_an_update_whose_licence_the_host_doesnt_know() {
    let clipboard = Rc::new(RefCell::new(MemoryClipboard::default()));
    let mut fixture = updating_panel(with_clipboard(
        &[Permission::Clipboard],
        Rc::<RefCell<MemoryClipboard>>::clone(&clipboard),
    ));
    // A context without a read licence, as outside a graph.
    assert!(fixture.update().is_ok());
    fixture.calls(vec![vec![copy_call("ab")]]);
    assert_eq!(fixture.panel.input(click()), Ok(handled()));
    assert_eq!(
        fixture.host_answers(),
        [refusal(
            ErrorKind::Denied,
            "the host can't tell what the node has read, so it can't check its licence"
        )]
    );
    assert_eq!(clipboard.borrow().text, None, "the clipboard holds nothing");
}

#[test]
fn the_services_show_whether_they_have_a_clipboard_and_not_its_text() {
    let clipboard = Rc::new(RefCell::new(MemoryClipboard {
        text: Some("BTCUSD".into()),
    }));
    let shown = alloc::format!("{:?}", with_clipboard(&[], clipboard));
    assert!(shown.contains("clipboard: Some(Clipboard)"), "{shown}");
    assert!(!shown.contains("BTCUSD"), "{shown}");
    let none = alloc::format!("{:?}", without_clipboard(&[]));
    assert!(none.contains("clipboard: None"), "{none}");
}
