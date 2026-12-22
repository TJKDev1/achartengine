use achart_abi::manifest::{Manifest, Orders, Permission, Role};
use achart_abi::{CallResult, CallValue, ErrorKind, HostError, HostRequest, HostResponse};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::{HostServices, Logs};
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{
    Grants, Limits, MAX_STORAGE_KEY_BYTES, MemoryStorage, NodeLink, Plugin, Region, Runtime,
    StorageBackend, StorageCall, copy_in, copy_out,
};

const PLUGIN: &str = "test.cache";

fn grants(permissions: &[Permission]) -> Grants {
    let manifest = Manifest {
        id: PLUGIN.into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: permissions.to_vec(),
        name: None,
        icon: None,
    };
    Grants::new(&manifest, permissions)
}

/// A plugin whose host calls `services` answer, and the link its node would get.
fn plugin_with(services: HostServices) -> (TestPlugin<HostServices>, NodeLink) {
    let link = services.link();
    let limits = Limits {
        fuel: 1000,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    (plugin, link)
}

/// A plugin granted storage, kept in `backend`.
fn plugin_storing_in(
    backend: Rc<RefCell<dyn StorageBackend>>,
) -> (TestPlugin<HostServices>, NodeLink) {
    let services = HostServices::new(Logs::new(), grants(&[Permission::Storage]))
        .with_storage(PLUGIN, backend);
    plugin_with(services)
}

/// Another handle on `backend`, as the services hold it.
fn shared<B: StorageBackend + 'static>(
    backend: &Rc<RefCell<B>>,
) -> Rc<RefCell<dyn StorageBackend>> {
    Rc::<RefCell<B>>::clone(backend)
}

fn memory() -> Rc<RefCell<MemoryStorage>> {
    Rc::new(RefCell::new(MemoryStorage::new(1024)))
}

/// Makes the host call `request` and returns the host's answer.
fn call(plugin: &mut TestPlugin<HostServices>, request: &HostRequest<'_>) -> HostResponse {
    let region = copy_in(plugin, &request.encode().unwrap()).unwrap();
    let results = plugin
        .call("ask_host", &[region.ptr.into(), region.len.into()])
        .unwrap();
    let answer = copy_out(plugin, Region::unpack(results[0])).unwrap();
    HostResponse::decode(&answer).unwrap()
}

fn refused(kind: ErrorKind, message: &str) -> HostResponse {
    HostResponse::Error(HostError {
        kind,
        message: message.into(),
    })
}

fn ok<T: CallValue>(id: u64, value: &T) -> CallResult {
    CallResult {
        id,
        outcome: Ok(value.encode().unwrap()),
    }
}

#[test]
fn storage_calls_answer_pending_and_their_results_reach_the_node() {
    let backend = memory();
    let (mut plugin, link) = plugin_storing_in(shared(&backend));
    let calls = [
        HostRequest::StorageSet {
            key: "b",
            value: &[2],
        },
        HostRequest::StorageSet {
            key: "a",
            value: &[1, 1],
        },
        HostRequest::StorageGet { key: "a" },
        HostRequest::StorageDelete { key: "a" },
        HostRequest::StorageGet { key: "a" },
        HostRequest::StorageKeys,
    ];
    for (id, request) in (0..).zip(&calls) {
        assert_eq!(
            call(&mut plugin, request),
            HostResponse::Pending { id },
            "{request:?}"
        );
    }
    assert!(link.has_results());
    assert_eq!(
        link.take_results(),
        [
            ok(0, &()),
            ok(1, &()),
            ok(2, &Some(vec![1_u8, 1])),
            ok(3, &()),
            ok(4, &None::<Vec<u8>>),
            ok(5, &vec![String::from("b")]),
        ],
        "each result in the order the backend finished the calls"
    );
    assert_eq!(
        backend.borrow().get(PLUGIN, "b"),
        Some(&[2][..]),
        "the store is the plugin's"
    );
}

#[test]
fn storage_needs_the_permission() {
    let backend = memory();
    let services =
        HostServices::new(Logs::new(), Grants::default()).with_storage(PLUGIN, shared(&backend));
    let (mut plugin, link) = plugin_with(services);
    let calls = [
        HostRequest::StorageGet { key: "a" },
        HostRequest::StorageSet {
            key: "a",
            value: &[1],
        },
        HostRequest::StorageDelete { key: "a" },
        HostRequest::StorageKeys,
    ];
    for request in calls {
        assert_eq!(
            call(&mut plugin, &request),
            refused(
                ErrorKind::Denied,
                "the plugin wasn't granted the storage permission"
            ),
            "{request:?}"
        );
    }
    assert!(!link.has_results(), "no call reached the backend");
    assert_eq!(backend.borrow().bytes(PLUGIN), 0, "nothing was stored");
}

#[test]
fn keys_must_be_1_to_256_bytes() {
    let (mut plugin, _link) = plugin_storing_in(memory());
    assert_eq!(
        call(&mut plugin, &HostRequest::StorageGet { key: "" }),
        refused(ErrorKind::Malformed, "a storage key can't be empty")
    );
    let longest = "k".repeat(MAX_STORAGE_KEY_BYTES);
    assert_eq!(
        call(&mut plugin, &HostRequest::StorageDelete { key: &longest }),
        HostResponse::Pending { id: 0 },
        "256 bytes"
    );
    let too_long = "k".repeat(MAX_STORAGE_KEY_BYTES + 1);
    assert_eq!(
        call(
            &mut plugin,
            &HostRequest::StorageSet {
                key: &too_long,
                value: &[]
            }
        ),
        refused(
            ErrorKind::TooLarge,
            "the storage key is 257 bytes, past the limit of 256"
        )
    );
    assert_eq!(
        call(&mut plugin, &HostRequest::StorageKeys),
        HostResponse::Pending { id: 1 },
        "a refused call takes no id"
    );
}

#[test]
fn storage_fails_without_a_backend_or_while_the_app_holds_it() {
    let services = HostServices::new(Logs::new(), grants(&[Permission::Storage]));
    let (mut plugin, _link) = plugin_with(services);
    assert_eq!(
        call(&mut plugin, &HostRequest::StorageKeys),
        refused(ErrorKind::Failed, "the app gives plugins no storage")
    );
    let backend = memory();
    let (mut plugin, _link) = plugin_storing_in(shared(&backend));
    let _held = backend.borrow_mut();
    assert_eq!(
        call(&mut plugin, &HostRequest::StorageKeys),
        refused(ErrorKind::Failed, "the app is using the storage backend")
    );
}

/// A backend that keeps its calls, to finish them when a test says.
#[derive(Default)]
struct Later {
    calls: Vec<(String, StorageCall)>,
}

impl StorageBackend for Later {
    fn start(&mut self, plugin: &str, call: StorageCall) {
        self.calls.push((plugin.into(), call));
    }

    fn clear(&mut self, _plugin: &str) -> Result<(), HostError> {
        Ok(())
    }
}

#[test]
fn a_backend_can_finish_calls_later_in_any_order() {
    let backend = Rc::new(RefCell::new(Later::default()));
    let (mut plugin, link) = plugin_storing_in(shared(&backend));
    call(&mut plugin, &HostRequest::StorageGet { key: "a" });
    call(&mut plugin, &HostRequest::StorageKeys);
    assert!(!link.has_results(), "nothing finished yet");
    let mut calls = backend.borrow_mut().calls.drain(..).collect::<Vec<_>>();
    let Some((plugin_id, StorageCall::Keys { done })) = calls.pop() else {
        panic!("the second call is keys");
    };
    assert_eq!(plugin_id, PLUGIN, "the backend gets the plugin's id");
    done.finish(Err(HostError {
        kind: ErrorKind::Failed,
        message: "the disk is gone".into(),
    }));
    drop(calls);
    assert_eq!(
        link.take_results(),
        [
            CallResult {
                id: 1,
                outcome: Err(HostError {
                    kind: ErrorKind::Failed,
                    message: "the disk is gone".into(),
                }),
            },
            CallResult {
                id: 0,
                outcome: Err(HostError {
                    kind: ErrorKind::Failed,
                    message: "the app dropped the call without finishing it".into(),
                }),
            },
        ],
        "the failure the backend gave, then the call it dropped"
    );
}

#[test]
fn a_forgotten_call_never_reaches_the_node() {
    let backend = Rc::new(RefCell::new(Later::default()));
    let (mut plugin, link) = plugin_storing_in(shared(&backend));
    call(&mut plugin, &HostRequest::StorageGet { key: "a" });
    call(&mut plugin, &HostRequest::StorageKeys);
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 0 }),
        HostResponse::Done,
        "before it finished"
    );
    for (_, storage_call) in backend.borrow_mut().calls.drain(..) {
        match storage_call {
            StorageCall::Get { done, .. } => done.finish(Ok(None)),
            StorageCall::Keys { done } => done.finish(Ok(Vec::new())),
            StorageCall::Set { .. } | StorageCall::Delete { .. } => {
                panic!("only a get and keys were made")
            }
        }
    }
    assert_eq!(
        link.take_results(),
        [ok(1, &Vec::<String>::new())],
        "only the call the plugin still wants"
    );
}

#[test]
fn forgetting_a_result_that_arrived_takes_it_back() {
    let (mut plugin, link) = plugin_storing_in(memory());
    call(
        &mut plugin,
        &HostRequest::StorageSet {
            key: "a",
            value: &[1],
        },
    );
    assert!(link.has_results(), "the memory backend finished it at once");
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 0 }),
        HostResponse::Done
    );
    assert!(
        !link.has_results(),
        "so the app doesn't wake the node for it"
    );
}

#[test]
fn only_a_waiting_call_can_be_forgotten() {
    let (mut plugin, link) = plugin_storing_in(memory());
    let not_waiting = |id: u64| {
        refused(
            ErrorKind::Malformed,
            &alloc::format!("no host call {id} is waiting for its result"),
        )
    };
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 0 }),
        not_waiting(0),
        "never started"
    );
    call(&mut plugin, &HostRequest::StorageKeys);
    link.take_results();
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 0 }),
        not_waiting(0),
        "taken by the node already"
    );
    call(&mut plugin, &HostRequest::StorageKeys);
    call(&mut plugin, &HostRequest::Forget { id: 1 });
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 1 }),
        not_waiting(1),
        "forgotten already"
    );
}

#[test]
fn nodes_of_one_plugin_share_its_store() {
    let backend = memory();
    let (mut first, _) = plugin_storing_in(shared(&backend));
    let (mut second, second_link) = plugin_storing_in(shared(&backend));
    let other = HostServices::new(Logs::new(), grants(&[Permission::Storage]))
        .with_storage("test.other", backend);
    let (mut other, other_link) = plugin_with(other);
    call(
        &mut first,
        &HostRequest::StorageSet {
            key: "a",
            value: &[1],
        },
    );
    call(&mut second, &HostRequest::StorageGet { key: "a" });
    call(&mut other, &HostRequest::StorageGet { key: "a" });
    assert_eq!(
        second_link.take_results(),
        [ok(0, &Some(vec![1_u8]))],
        "the same plugin"
    );
    assert_eq!(
        other_link.take_results(),
        [ok(0, &None::<Vec<u8>>)],
        "another plugin"
    );
}

#[test]
fn a_plugin_with_any_permission_but_orders_is_journaled() {
    let cases = [
        (Vec::new(), false),
        (vec![Permission::Storage], true),
        (vec![Permission::Notify], true),
        (vec![Permission::Orders(Orders::Live)], false),
        (
            vec![Permission::Orders(Orders::Paper), Permission::Notify],
            true,
        ),
    ];
    for (permissions, journaled) in cases {
        let services = HostServices::new(Logs::new(), grants(&permissions));
        assert_eq!(services.link().journaled(), journaled, "{permissions:?}");
    }
}

#[test]
fn the_link_carries_the_granted_orders() {
    for orders in [None, Some(Orders::Paper), Some(Orders::Live)] {
        let permissions: Vec<Permission> = orders.map(Permission::Orders).into_iter().collect();
        let services = HostServices::new(Logs::new(), grants(&permissions));
        assert_eq!(services.grants().orders(), orders, "the grants");
        assert_eq!(services.link().granted_orders(), orders, "the link");
    }
}

#[test]
fn the_link_says_whether_the_plugin_reaches_the_network() {
    let cases = [
        (Vec::new(), false),
        (vec![Permission::Storage], false),
        (vec![Permission::Net(vec!["api.example.com".into()])], true),
    ];
    for (permissions, networked) in cases {
        let services = HostServices::new(Logs::new(), grants(&permissions));
        assert_eq!(services.link().networked(), networked, "{permissions:?}");
    }
}

#[test]
fn the_services_show_the_plugin_they_store_for() {
    let services = HostServices::new(Logs::new(), Grants::default()).with_storage(PLUGIN, memory());
    let shown = alloc::format!("{services:?}");
    assert!(
        shown.contains(r#"storage: Some(Backend { plugin: "test.cache", .. })"#),
        "{shown}"
    );
}
