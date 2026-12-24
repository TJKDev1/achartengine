use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::{CallValue as _, ErrorKind, HostError, HostRequest, HostResponse};
use achart_core::NodeId;
use alloc::collections::BTreeSet;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::{Claims, MAX_CLAIM_BYTES, MAX_CLAIMS};
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{
    Grants, HostServices, Limits, Logs, MemoryStorage, NodeLink, Plugin as _, Region, Runtime as _,
    copy_in, copy_out,
};

const PLUGIN: &str = "test.paper";

/// The services of a node of `plugin` that was granted storage.
fn storing(plugin: &str) -> HostServices {
    let permissions = [Permission::Storage];
    let manifest = Manifest {
        id: plugin.into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: permissions.to_vec(),
        ..Manifest::BLANK
    };
    HostServices::new(Logs::new(), Grants::new(&manifest, &permissions))
        .with_storage(plugin, Rc::new(RefCell::new(MemoryStorage::new(1024))))
}

/// The same in an app that answers claims.
fn services(plugin: &str) -> HostServices {
    storing(plugin).with_claims()
}

/// An instance of a plugin, as a node runs one.
struct Instance {
    plugin: TestPlugin<HostServices>,
    link: NodeLink,
}

impl Instance {
    fn new(services: HostServices) -> Self {
        let link = services.link();
        let limits = Limits {
            fuel: 10_000,
            memory_bytes: 2 * 64 * 1024,
            deadline_ticks: None,
        };
        let plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
        Self { plugin, link }
    }

    fn of(plugin: &str) -> Self {
        Self::new(services(plugin))
    }

    /// One whose Init claims `name`.
    fn claiming(name: &str) -> Self {
        let mut instance = Self::of(PLUGIN);
        instance.claim(name);
        instance
    }

    fn call(&mut self, request: &HostRequest<'_>) -> HostResponse {
        let plugin = &mut self.plugin;
        let region = copy_in(plugin, &request.encode().unwrap()).unwrap();
        let results = plugin
            .call("ask_host", &[region.ptr.into(), region.len.into()])
            .unwrap();
        let answer = copy_out(plugin, Region::unpack(results[0])).unwrap();
        HostResponse::decode(&answer).unwrap()
    }

    fn claim(&mut self, name: &str) {
        let answer = self.call(&HostRequest::StorageClaim { name });
        assert!(matches!(answer, HostResponse::Pending { .. }), "{answer:?}");
    }

    /// What the claims it made were answered since the last look.
    fn told(&self) -> Vec<Result<bool, HostError>> {
        let results = self.link.take_results().into_iter();
        results
            .map(|result| result.outcome.map(|value| bool::decode(&value).unwrap()))
            .collect()
    }
}

/// What several apps lock, as the files in a folder they share.
#[derive(Clone, Debug, Default)]
struct Folder(Rc<RefCell<BTreeSet<String>>>);

#[derive(Debug)]
struct Lock {
    folder: Folder,
    file: String,
}

impl Folder {
    fn lock(&self, plugin: &str, name: &str) -> Option<Lock> {
        let file = [plugin, " ", name].concat();
        self.0.borrow_mut().insert(file.clone()).then(|| Lock {
            folder: self.clone(),
            file,
        })
    }

    fn locked(&self) -> Vec<String> {
        self.0.borrow().iter().cloned().collect()
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        self.folder.0.borrow_mut().remove(&self.file);
    }
}

/// An app that shares `folder` with others.
#[derive(Default)]
struct App {
    folder: Folder,
    claims: Claims<Lock>,
}

impl App {
    fn settle(&mut self, nodes: &[(usize, &Instance)]) {
        let nodes = nodes
            .iter()
            .map(|&(id, instance)| (NodeId::from_index(id), &instance.link));
        self.claims
            .settle(nodes, |plugin, name| Ok(self.folder.lock(plugin, name)));
    }

    fn holder(&self, name: &str) -> Option<usize> {
        self.claims.holder(PLUGIN, name).map(NodeId::index)
    }
}

fn refused(kind: ErrorKind, message: &str) -> HostResponse {
    HostResponse::Error(HostError {
        kind,
        message: message.into(),
    })
}

#[test]
fn the_first_of_two_nodes_holds_a_name_until_it_is_gone() {
    let mut app = App::default();
    let (first, mut second) = (Instance::claiming("a"), Instance::claiming("a"));
    second.claim("b");
    assert!(!first.link.has_results(), "the app answers later");
    app.settle(&[(1, &first), (2, &second)]);
    assert_eq!(first.told(), [Ok(true)]);
    assert_eq!(second.told(), [Ok(false), Ok(true)], "a, then b");
    app.settle(&[(1, &first), (2, &second)]);
    assert_eq!(app.folder.locked(), ["test.paper a", "test.paper b"]);
    second.claim("a");
    app.settle(&[(2, &second)]);
    assert_eq!(second.told(), [Ok(true)], "the first is gone");
    assert_eq!(app.holder("a"), Some(2));
}

#[test]
fn a_node_that_claims_its_own_name_again_still_holds_it() {
    let mut app = App::default();
    let mut node = Instance::claiming("a");
    node.claim("a");
    app.settle(&[(1, &node)]);
    node.claim("a");
    app.settle(&[(1, &node)]);
    assert_eq!(node.told(), [Ok(true), Ok(true), Ok(true)]);
}

#[test]
fn plugins_dont_share_names() {
    let mut app = App::default();
    let (ours, mut other) = (Instance::claiming("a"), Instance::of("test.other"));
    other.claim("a");
    app.settle(&[(1, &ours), (2, &other)]);
    assert_eq!(ours.told(), [Ok(true)]);
    assert_eq!(other.told(), [Ok(true)]);
}

#[test]
fn a_node_built_anew_keeps_a_name_it_claims_again() {
    let mut app = App::default();
    let (old, mut rival) = (Instance::claiming("a"), Instance::of(PLUGIN));
    app.settle(&[(2, &old), (1, &rival)]);
    old.link.mark_updated();
    // One that claims in its first Update, after the app settled once.
    let mut new = Instance::of(PLUGIN);
    rival.claim("a");
    app.settle(&[(1, &rival), (2, &new)]);
    assert_eq!(rival.told(), [Ok(false)], "it is still the node's");
    new.link.mark_updated();
    new.claim("a");
    rival.claim("a");
    app.settle(&[(1, &rival), (2, &new)]);
    assert_eq!(rival.told(), [Ok(false)], "though it comes first");
    assert_eq!(new.told(), [Ok(true)]);
    app.settle(&[(1, &rival), (2, &new)]);
    assert_eq!(app.holder("a"), Some(2), "and keeps it");
}

#[test]
fn a_node_built_anew_frees_a_name_it_doesnt_claim_in_its_first_update() {
    let mut app = App::default();
    let (old, mut rival) = (Instance::claiming("a"), Instance::of(PLUGIN));
    app.settle(&[(1, &old), (2, &rival)]);
    let new = Instance::claiming("b");
    app.settle(&[(1, &new), (2, &rival)]);
    assert_eq!(app.folder.locked(), ["test.paper a", "test.paper b"]);
    new.link.mark_updated();
    rival.claim("a");
    app.settle(&[(1, &new), (2, &rival)]);
    assert_eq!(rival.told(), [Ok(true)]);
    assert_eq!((app.holder("a"), app.holder("b")), (Some(2), Some(1)));
}

#[test]
fn an_instance_that_never_joins_the_graph_takes_nothing() {
    let mut app = App::default();
    let refused = Instance::claiming("a");
    app.settle(&[]);
    assert_eq!(app.folder.locked(), [""; 0]);
    assert!(!refused.link.has_results());
}

#[test]
fn a_forgotten_claim_takes_nothing() {
    let mut app = App::default();
    let mut node = Instance::claiming("a");
    let forget = HostRequest::Forget { id: 0 };
    assert_eq!(node.call(&forget), HostResponse::Done);
    app.settle(&[(1, &node)]);
    assert_eq!(app.holder("a"), None);
    assert!(!node.link.has_results());
}

#[test]
fn a_name_that_another_app_locked_is_free_once_that_app_drops_its_claims() {
    let mut app = App::default();
    let mut other = App {
        folder: app.folder.clone(),
        ..App::default()
    };
    let (mut node, theirs) = (Instance::claiming("a"), Instance::claiming("a"));
    other.settle(&[(1, &theirs)]);
    app.settle(&[(1, &node)]);
    assert_eq!(node.told(), [Ok(false)]);
    drop(other);
    node.claim("a");
    app.settle(&[(1, &node)]);
    assert_eq!(node.told(), [Ok(true)]);
}

#[test]
fn a_lock_that_cant_be_made_fails_the_claim() {
    let mut claims = Claims::<()>::default();
    let node = Instance::claiming("a");
    let error = HostError {
        kind: ErrorKind::Failed,
        message: "no locks here".into(),
    };
    claims.settle([(NodeId::from_index(1), &node.link)], |_, _| {
        Err(error.clone())
    });
    assert_eq!(node.told(), [Err(error)]);
    assert_eq!(claims.holder(PLUGIN, "a"), None);
}

#[test]
fn copied_stores_have_the_same_claims_with_locks_of_their_own() {
    let mut app = App::default();
    let mut node = Instance::claiming("a");
    app.settle(&[(7, &node)]);
    node.link.mark_updated();
    let folder = Folder::default();
    let claims = app
        .claims
        .with_locks(|plugin, name| folder.lock(plugin, name).unwrap());
    let mut copy = App { folder, claims };
    assert_eq!(app.folder.locked(), ["test.paper a"], "it keeps its own");
    drop(app);
    node.claim("a");
    let mut rival = Instance::claiming("a");
    copy.settle(&[(1, &rival), (7, &node)]);
    assert_eq!(node.told(), [Ok(true), Ok(true)]);
    assert_eq!(rival.told(), [Ok(false)]);
    copy.settle(&[(7, &node)]);
    assert_eq!(copy.folder.locked(), ["test.paper a"]);
    rival.claim("a");
    copy.settle(&[(1, &rival)]);
    assert_eq!(rival.told(), [Ok(true)]);
}

#[test]
fn a_plugins_nodes_hold_at_most_256_names() {
    let mut app = App::default();
    let (mut many, mut rival) = (Instance::of(PLUGIN), Instance::of(PLUGIN));
    let mut other = Instance::of("test.other");
    for name in 0..MAX_CLAIMS {
        many.claim(&alloc::format!("{name}"));
    }
    rival.claim("one more");
    rival.claim("0");
    other.claim("one more");
    app.settle(&[(1, &many), (2, &rival), (3, &other)]);
    assert!(many.told().iter().all(|told| *told == Ok(true)));
    let full = HostError {
        kind: ErrorKind::TooLarge,
        message: "the plugin's nodes hold 256 names already".into(),
    };
    assert_eq!(rival.told(), [Err(full), Ok(false)]);
    assert_eq!(other.told(), [Ok(true)], "another plugin's");
    rival.claim("one more");
    app.settle(&[(2, &rival)]);
    assert_eq!(rival.told(), [Ok(true)], "they are free again");
}

#[test]
fn a_claimed_name_is_1_to_64_bytes() {
    let mut node = Instance::of(PLUGIN);
    let longest = "k".repeat(MAX_CLAIM_BYTES);
    node.claim(&longest);
    let too_long = "k".repeat(MAX_CLAIM_BYTES + 1);
    let mut claim = |name| node.call(&HostRequest::StorageClaim { name });
    let empty = refused(ErrorKind::Malformed, "a claimed name can't be empty");
    assert_eq!(claim(""), empty);
    let message = "the claimed name is 65 bytes, past the limit of 64";
    assert_eq!(claim(&too_long), refused(ErrorKind::TooLarge, message));
    let next = HostResponse::Pending { id: 1 };
    assert_eq!(claim("a"), next, "a refused call takes no id");
}

#[test]
fn a_claim_needs_the_permission_and_a_node_and_an_app_that_answers_it() {
    let claim = |services| Instance::new(services).call(&HostRequest::StorageClaim { name: "a" });
    let storage = Rc::new(RefCell::new(MemoryStorage::new(1024)));
    let ungranted = HostServices::new(Logs::new(), Grants::default())
        .with_storage(PLUGIN, storage)
        .with_claims();
    let message = "the plugin wasn't granted the storage permission";
    assert_eq!(claim(ungranted), refused(ErrorKind::Denied, message));
    for (services, message) in [
        (
            services(PLUGIN).for_catalog(),
            "a catalog can't claim a name",
        ),
        (
            services(PLUGIN).for_palette(),
            "a palette instance can't claim a name",
        ),
        (
            services(PLUGIN).for_quotes(),
            "a quotes instance can't claim a name",
        ),
    ] {
        assert_eq!(claim(services), refused(ErrorKind::Denied, message));
    }
    let message = "the app lets no node claim a name";
    assert_eq!(claim(storing(PLUGIN)), refused(ErrorKind::Failed, message));
}
