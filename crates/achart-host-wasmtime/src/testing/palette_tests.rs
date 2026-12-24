//! Integration tests running palette providers over wasmtime (ADR 0075).

use achart_abi::commands::{StaticCommand, StaticCommands};
use achart_abi::manifest::{self, Permission, Role, StaticManifest, StaticPermission};
use achart_abi::palette::{
    ASK_SERVICE, ASK_VERSION, AskAnswer, AskRequest, ChartContext, PanePlace, PlanStep, Row,
    RowAction, SEARCH_SERVICE, SEARCH_VERSION, Scope, SearchAnswer, SearchRequest,
};
use achart_abi::services::{self, StaticNeeded, StaticProvided, StaticServices};
use achart_abi::{
    ErrorKind, HostError, HostRequest, HttpMethod, HttpResponse, LogLevel, Response, Settings,
    SettingsCodec as _,
};
use achart_core::{
    Column, ColumnSpec, ColumnType, ColumnValues, Dataset, Licence, LicenceRule, Rng, Schema,
    Timestamp,
};
use achart_host::{HostServices, Limits, Runtime as _, with_section};

use crate::WasmtimeRuntime;
use crate::testing::{TestHost, TestPalette, plugin_catalog_in, plugin_node_in, plugin_palette_in};

const FUEL: u64 = 10_000_000;
const PLUGIN: &str = "test.palette";
const CALLER: &str = "test.caller";
const CATALOG_SERVICE: &str = "source.catalog";
const ALLOC_START: u32 = 32_768;

/// What a scripted host call inside a test WASM module expects back from `achart::host_call`.
#[derive(Clone, Copy)]
enum Expect {
    Done,
    Pending,
    Denied,
}

/// One scripted `call` invocation inside the test WASM module.
struct Step {
    /// Expected Request tag byte (`0` Init, `1` Update, `17` `InitCatalog`, `18` `InitPalette`).
    expected_tag: u8,
    /// Encoded `HostRequest` bytes and what response kind the WASM code asserts.
    host_calls: Vec<(Vec<u8>, Expect)>,
    /// Encoded `Response` to return, or `None` to trap with `unreachable`.
    response: Option<Vec<u8>>,
}

/// A [`Step`] whose blobs have been placed into linear memory.
struct PlacedStep {
    tag: u8,
    calls: Vec<((u32, u32), Expect)>,
    response: Option<(u32, u32)>,
}

/// Builds a binary WASM module (`\0asm\x01\0\0\0`) whose `call` export runs `steps` in order,
/// checking each incoming request's tag byte and every `host_call` response's tag and error kind.
fn build_wasm(steps: &[Step]) -> Vec<u8> {
    let mut data = Vec::new();
    let mut alloc_data = |bytes: &[u8]| -> (u32, u32) {
        let ptr = u32::try_from(data.len()).unwrap();
        let len = u32::try_from(bytes.len()).unwrap();
        data.extend_from_slice(bytes);
        (ptr, len)
    };
    let placed: Vec<PlacedStep> = steps
        .iter()
        .map(|step| PlacedStep {
            tag: step.expected_tag,
            calls: step
                .host_calls
                .iter()
                .map(|(bytes, expect)| (alloc_data(bytes), *expect))
                .collect(),
            response: step.response.as_deref().map(&mut alloc_data),
        })
        .collect();
    assert!(
        data.len() <= usize::try_from(ALLOC_START).unwrap(),
        "test data fits below the bump allocator"
    );

    let mut wasm = b"\0asm\x01\0\0\0".to_vec();
    push_section(&mut wasm, 1, &type_section());
    push_section(&mut wasm, 2, &import_section());
    push_section(&mut wasm, 3, &[3, 1, 2, 0]);
    push_section(&mut wasm, 5, &[1, 0, 4]);
    push_section(&mut wasm, 6, &global_section());
    push_section(&mut wasm, 7, &export_section());
    push_section(&mut wasm, 10, &code_section(&placed));
    push_section(&mut wasm, 11, &data_section(&data));
    wasm
}

fn push_leb(out: &mut Vec<u8>, mut value: u32) {
    loop {
        let mut byte = u8::try_from(value & 0x7f).unwrap();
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

fn push_i32_const(out: &mut Vec<u8>, value: u32) {
    out.push(0x41);
    let mut v = value;
    loop {
        let mut byte = u8::try_from(v & 0x7f).unwrap();
        v >>= 7;
        let more = v != 0 || (byte & 0x40) != 0;
        if more {
            byte |= 0x80;
        }
        out.push(byte);
        if !more {
            break;
        }
    }
}

fn push_i64_const(out: &mut Vec<u8>, mut value: u64) {
    out.push(0x42);
    loop {
        let mut byte = u8::try_from(value & 0x7f).unwrap();
        value >>= 7;
        let more = value != 0 || (byte & 0x40) != 0;
        if more {
            byte |= 0x80;
        }
        out.push(byte);
        if !more {
            break;
        }
    }
}

fn push_section(wasm: &mut Vec<u8>, id: u8, payload: &[u8]) {
    wasm.push(id);
    push_leb(wasm, u32::try_from(payload.len()).unwrap());
    wasm.extend_from_slice(payload);
}

fn push_name(out: &mut Vec<u8>, name: &str) {
    push_leb(out, u32::try_from(name.len()).unwrap());
    out.extend_from_slice(name.as_bytes());
}

fn type_section() -> Vec<u8> {
    vec![
        3, // 3 function types:
        0x60, 2, 0x7f, 0x7f, 1, 0x7e, // 0: (i32, i32) -> i64
        0x60, 1, 0x7f, 1, 0x7f, // 1: (i32) -> i32
        0x60, 2, 0x7f, 0x7f, 0, // 2: (i32, i32) -> ()
    ]
}

fn import_section() -> Vec<u8> {
    let mut out = vec![1];
    push_name(&mut out, "achart");
    push_name(&mut out, "host_call");
    out.extend_from_slice(&[0x00, 0]);
    out
}

fn global_section() -> Vec<u8> {
    // 2 mutable i32 globals:
    //   global 0: bump allocator pointer, starting at ALLOC_START
    //   global 1: call step counter, starting at 0
    let mut out = vec![2];
    out.extend_from_slice(&[0x7f, 1]); // (mut i32)
    push_i32_const(&mut out, ALLOC_START);
    out.push(0x0b); // end
    out.extend_from_slice(&[0x7f, 1, 0x41, 0x00, 0x0b]); // (mut i32) = i32.const 0; end
    out
}

fn export_section() -> Vec<u8> {
    let mut out = vec![4];
    for (name, kind, idx) in [
        ("memory", 0x02_u8, 0_u32),
        ("alloc", 0x00, 1),
        ("free", 0x00, 2),
        ("call", 0x00, 3),
    ] {
        push_name(&mut out, name);
        out.push(kind);
        push_leb(&mut out, idx);
    }
    out
}

fn code_section(steps: &[PlacedStep]) -> Vec<u8> {
    let mut out = vec![3]; // 3 defined functions: alloc, free, call
    // alloc(local 0: len) -> i32; local 1: saved bump pointer.
    let alloc_body = vec![
        1, 1, 0x7f, // 1 i32 local (local 1)
        0x23, 0, // global.get 0 (bump ptr)
        0x22, 1, // local.tee 1
        0x20, 0,    // local.get 0 (len)
        0x6a, // i32.add
        0x24, 0, // global.set 0 (advance bump ptr)
        0x20, 1,    // local.get 1 (return old ptr)
        0x0b, // end
    ];
    push_leb(&mut out, u32::try_from(alloc_body.len()).unwrap());
    out.extend_from_slice(&alloc_body);
    // free(ptr, len): 2-byte no-op body (0 locals; end).
    out.extend_from_slice(&[2, 0, 0x0b]);
    let call_body = encode_call_body(steps);
    push_leb(&mut out, u32::try_from(call_body.len()).unwrap());
    out.extend_from_slice(&call_body);
    out
}

fn encode_call_body(steps: &[PlacedStep]) -> Vec<u8> {
    // call(local 0: req_ptr, local 1: req_len) -> i64
    //   local 2: current step index (snapshot of global 1)
    //   local 3: response pointer from achart::host_call
    let mut body = vec![
        1, 2, 0x7f, // 2 i32 locals (local 2, local 3)
        0x23, 1, // global.get 1 (step counter)
        0x22, 2, // local.tee 2 (save current step)
        0x41, 1,    // i32.const 1
        0x6a, // i32.add
        0x24, 1, // global.set 1 (advance step counter)
    ];
    for (idx, step) in steps.iter().enumerate() {
        let step_num = u32::try_from(idx).unwrap();
        body.extend_from_slice(&[0x20, 2]); // local.get 2 (current step)
        push_i32_const(&mut body, step_num);
        body.extend_from_slice(&[0x46, 0x04, 0x40]); // i32.eq; if (void)
        // Incoming Request is `[tag, ...]`: byte 1 holds the tag.
        body.extend_from_slice(&[0x20, 0, 0x2d, 0, 1]); // local.get 0; i32.load8_u offset=1
        push_i32_const(&mut body, u32::from(step.tag));
        body.extend_from_slice(&[0x47, 0x04, 0x40, 0x00, 0x0b]); // i32.ne; if unreachable; end
        for &((ptr, len), expect) in &step.calls {
            emit_host_call_check(&mut body, ptr, len, expect);
        }
        match step.response {
            Some((rptr, rlen)) => {
                // Return packed `(rptr << 32) | rlen`.
                push_i64_const(&mut body, (u64::from(rptr) << 32) | u64::from(rlen));
                body.push(0x0f); // return
            }
            None => body.push(0x00), // unreachable (intentional trap)
        }
        body.push(0x0b); // end (step branch)
    }
    body.extend_from_slice(&[0x00, 0x0b]); // unreachable (extra call); end
    body
}

fn emit_host_call_check(body: &mut Vec<u8>, ptr: u32, len: u32, expect: Expect) {
    push_i32_const(body, ptr);
    push_i32_const(body, len);
    // call 0 (achart::host_call) -> (resp_ptr << 32) | resp_len; store resp_ptr in local 3.
    body.extend_from_slice(&[
        0x10, 0, // call 0 (achart::host_call)
        0x42, 32,   // i64.const 32
        0x88, // i64.shr_u
        0xa7, // i32.wrap_i64
        0x21, 3, // local.set 3 (resp_ptr)
    ]);
    let expected_tag: u32 = match expect {
        Expect::Done => 0,
        Expect::Pending => 1,
        Expect::Denied => 2,
    };
    body.extend_from_slice(&[0x20, 3, 0x2d, 0, 1]); // local.get 3; i32.load8_u offset=1 (tag)
    push_i32_const(body, expected_tag);
    body.extend_from_slice(&[0x47, 0x04, 0x40, 0x00, 0x0b]); // i32.ne; if unreachable; end
    if matches!(expect, Expect::Denied) {
        // `[2, kind, message]`: byte 2 is `ErrorKind::Denied` (0).
        body.extend_from_slice(&[
            0x20, 3, 0x2d, 0, 2, // local.get 3; i32.load8_u offset=2 (error kind)
            0x41, 0, // i32.const 0 (ErrorKind::Denied)
            0x47, 0x04, 0x40, 0x00, 0x0b, // i32.ne; if unreachable; end
        ]);
    }
}

fn data_section(data: &[u8]) -> Vec<u8> {
    let mut out = vec![1, 0, 0x41, 0, 0x0b];
    push_leb(&mut out, u32::try_from(data.len()).unwrap());
    out.extend_from_slice(data);
    out
}

fn encode_req(request: &HostRequest<'_>) -> Vec<u8> {
    request.encode().unwrap()
}

fn no_ports() -> Vec<u8> {
    Response::Ports {
        inputs: Vec::new(),
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    }
    .encode()
    .unwrap()
}

fn empty_changes(seed: u64) -> Vec<u8> {
    Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(seed),
        update_again: false,
    }
    .encode()
    .unwrap()
}

const PALETTE_MANIFEST_V1: StaticManifest = StaticManifest {
    id: PLUGIN,
    version: "1.0.0",
    roles: &[Role::Compute],
    permissions: &[
        StaticPermission::Storage,
        StaticPermission::Net(&["api.example.com"]),
        StaticPermission::Bus {
            publish: &["alert"],
            subscribe: &["alert"],
        },
        StaticPermission::Clipboard,
        StaticPermission::FilesPick,
        StaticPermission::ReadGraph,
    ],
    ..StaticManifest::BLANK
};

const PALETTE_MANIFEST_V2: StaticManifest = StaticManifest {
    id: PLUGIN,
    version: "2.0.0",
    roles: &[Role::Compute],
    permissions: &[
        StaticPermission::Storage,
        StaticPermission::Net(&["api.example.com", "evil.example.com"]),
    ],
    ..StaticManifest::BLANK
};

const PALETTE_SERVICES: StaticServices = StaticServices {
    provides: &[
        StaticProvided {
            name: SEARCH_SERVICE,
            version: SEARCH_VERSION,
        },
        StaticProvided {
            name: ASK_SERVICE,
            version: ASK_VERSION,
        },
        StaticProvided {
            name: CATALOG_SERVICE,
            version: "0.1.0",
        },
    ],
    needs: &[StaticNeeded {
        name: "greeting",
        range: "^1.0",
    }],
};

const PALETTE_COMMANDS: StaticCommands = StaticCommands {
    commands: &[StaticCommand::new("run", "Run")],
    keybindings: &[],
    menu: &[],
};

fn attach_sections(
    base: &[u8],
    manifest: &[u8],
    services: &[u8],
    commands: Option<&[u8]>,
) -> Vec<u8> {
    let wasm = with_section(base, manifest::SECTION, manifest).unwrap();
    let mut wasm = with_section(&wasm, services::SECTION, services).unwrap();
    if let Some(commands) = commands {
        wasm = with_section(&wasm, achart_abi::commands::SECTION, commands).unwrap();
    }
    wasm
}

/// Encodes a `const` manifest, services or commands value into its custom section bytes.
macro_rules! encoded {
    ($value:expr) => {
        $value
            .encode::<{ $value.encoded_len() }>()
            .unwrap()
            .to_vec()
    };
}

fn palette_wasm(steps: &[Step], manifest: &[u8]) -> Vec<u8> {
    attach_sections(
        &build_wasm(steps),
        manifest,
        &encoded!(PALETTE_SERVICES),
        Some(&encoded!(PALETTE_COMMANDS)),
    )
}

fn serve_both_step() -> Step {
    Step {
        expected_tag: 18,
        host_calls: vec![
            (
                encode_req(&HostRequest::Serve {
                    service: SEARCH_SERVICE,
                }),
                Expect::Pending,
            ),
            (
                encode_req(&HostRequest::Serve {
                    service: ASK_SERVICE,
                }),
                Expect::Pending,
            ),
        ],
        response: Some(no_ports()),
    }
}

fn step_palette(host: &TestHost, palette: &mut TestPalette, now: i64) -> Result<(), String> {
    let _unreached = host.bus.deliver();
    let mut outcome = Ok(());
    if palette.has_work() {
        outcome = palette
            .update(Timestamp(now))
            .map_err(|error| error.message);
    }
    let _unreached = host.bus.deliver();
    outcome
}

fn empty_settings() -> Vec<u8> {
    Settings::new().encode().unwrap()
}

fn sample_search_answer() -> SearchAnswer {
    SearchAnswer::Rows(vec![Row {
        id: "btc-usd".into(),
        title: "BTC/USD".into(),
        hint: "Spot".into(),
        action: RowAction::Symbol("BTCUSD".into()),
    }])
}

fn sample_ask_answer() -> AskAnswer {
    AskAnswer::Answer {
        text: "Looks bullish".into(),
        plan: Some(vec![PlanStep::Add {
            plugin: "achart.sma".into(),
            inputs: Settings::new().with("period", 20_i64),
            place: PanePlace::Price,
        }]),
    }
}

fn answer_both_wasm(search_bytes: &[u8], ask_bytes: &[u8]) -> Vec<u8> {
    palette_wasm(
        &[
            serve_both_step(),
            Step {
                expected_tag: 1,
                host_calls: vec![
                    (
                        encode_req(&HostRequest::Respond {
                            request: 0,
                            response: search_bytes,
                        }),
                        Expect::Done,
                    ),
                    (
                        encode_req(&HostRequest::Respond {
                            request: 1,
                            response: ask_bytes,
                        }),
                        Expect::Done,
                    ),
                ],
                response: Some(empty_changes(9)),
            },
        ],
        &encoded!(PALETTE_MANIFEST_V1),
    )
}

#[test]
fn wasmtime_palette_answers_search_and_ask_via_call_palette() {
    let search_answer = sample_search_answer();
    let ask_answer = sample_ask_answer();
    let wasm = answer_both_wasm(
        &search_answer.encode().unwrap(),
        &ask_answer.encode().unwrap(),
    );
    let host = TestHost::default();
    let mut palette = plugin_palette_in(&host, &wasm, &empty_settings(), FUEL, 7).unwrap();

    let search_req = SearchRequest {
        query: "btc".into(),
        scope: Some(Scope::Symbols),
        limit: 5,
    };
    let ask_req = AskRequest {
        question: "Trend?".into(),
        context: Some(ChartContext {
            symbol: "BTCUSD".into(),
            timeframe: "1h".into(),
            visible: None,
            nodes: Vec::new(),
            rows: None,
        }),
        thread: 1,
    };
    let search_reply = host
        .bus
        .call_palette(
            PLUGIN,
            SEARCH_SERVICE,
            search_req.encode().unwrap(),
            Licence::default(),
        )
        .unwrap();
    let ask_reply = host
        .bus
        .call_palette(
            PLUGIN,
            ASK_SERVICE,
            ask_req.encode().unwrap(),
            Licence::default(),
        )
        .unwrap();
    step_palette(&host, &mut palette, 1).unwrap();

    let decoded = SearchAnswer::decode(&search_reply.take().unwrap().unwrap().message).unwrap();
    assert_eq!(decoded.check_limit(&search_req), Ok(()), "limit ok");
    assert_eq!(decoded, search_answer, "search answer round-trips");
    let decoded_ask = AskAnswer::decode(&ask_reply.take().unwrap().unwrap().message).unwrap();
    assert_eq!(decoded_ask, ask_answer, "ask answer round-trips");
}

fn refusal_probe_wasm() -> Vec<u8> {
    palette_wasm(
        &[Step {
            expected_tag: 18,
            host_calls: vec![
                (
                    encode_req(&HostRequest::Publish {
                        topic: "alert",
                        message: b"leak",
                    }),
                    Expect::Denied,
                ),
                (
                    encode_req(&HostRequest::Subscribe { topic: "alert" }),
                    Expect::Denied,
                ),
                (
                    encode_req(&HostRequest::CallService {
                        service: "greeting",
                        request: b"hi",
                    }),
                    Expect::Denied,
                ),
                (encode_req(&HostRequest::HandleCommands), Expect::Denied),
                (
                    encode_req(&HostRequest::Log {
                        level: LogLevel::Info,
                        message: "all-refused",
                    }),
                    Expect::Done,
                ),
            ],
            response: Some(no_ports()),
        }],
        &encoded!(PALETTE_MANIFEST_V1),
    )
}

#[test]
fn wasmtime_palette_refuses_bus_commands_clipboard_files_and_read_graph() {
    let wasm = refusal_probe_wasm();
    let host = TestHost::default();
    let manifest = achart_host::read_manifest(&wasm).unwrap();
    let host_services = HostServices::new(
        host.logs.clone(),
        achart_host::Grants::new(&manifest, &manifest.permissions),
    )
    .with_bus(host.bus.clone())
    .with_services(&manifest.id, achart_host::read_services(&wasm).unwrap())
    .with_commands(&manifest.id, achart_host::read_commands(&wasm).unwrap())
    .for_palette();

    for permission in [
        Permission::Clipboard,
        Permission::FilesPick,
        Permission::ReadGraph,
        Permission::Bus {
            publish: vec!["alert".into()],
            subscribe: Vec::new(),
        },
    ] {
        assert!(
            !host_services.grants().allows(&permission),
            "refused grant: {permission:?}"
        );
    }

    let link = host_services.link();
    let runtime = WasmtimeRuntime::new().unwrap();
    let module = runtime.load(&wasm).unwrap();
    let limits = Limits {
        fuel: FUEL,
        memory_bytes: 64 << 20,
        deadline_ticks: None,
    };
    let instance = runtime.instantiate(&module, limits, host_services).unwrap();
    let _palette =
        achart_host::PluginPalette::open(instance, &empty_settings(), FUEL, 1, link).unwrap();
    assert_eq!(
        host.logs
            .take()
            .first()
            .map(|line| (line.message.as_str(), line.step)),
        Some(("all-refused", None)),
        "WASM verified every Denied refusal during InitPalette, without a step"
    );
}

fn caller_wasm() -> Vec<u8> {
    const CALLER_MANIFEST: StaticManifest = StaticManifest {
        id: CALLER,
        version: "1.0.0",
        roles: &[Role::Compute],
        permissions: &[],
        ..StaticManifest::BLANK
    };
    const CALLER_SERVICES: StaticServices = StaticServices {
        provides: &[],
        needs: &[
            StaticNeeded {
                name: SEARCH_SERVICE,
                range: "^0.1",
            },
            StaticNeeded {
                name: ASK_SERVICE,
                range: "^0.2",
            },
        ],
    };
    let steps = [Step {
        expected_tag: 0,
        host_calls: vec![
            (
                encode_req(&HostRequest::CallService {
                    service: SEARCH_SERVICE,
                    request: b"q",
                }),
                Expect::Pending,
            ),
            (
                encode_req(&HostRequest::CallService {
                    service: ASK_SERVICE,
                    request: b"q",
                }),
                Expect::Pending,
            ),
        ],
        response: Some(no_ports()),
    }];
    attach_sections(
        &build_wasm(&steps),
        &CALLER_MANIFEST
            .encode::<{ CALLER_MANIFEST.encoded_len() }>()
            .unwrap(),
        &CALLER_SERVICES
            .encode::<{ CALLER_SERVICES.encoded_len() }>()
            .unwrap(),
        None,
    )
}

#[test]
fn wasmtime_plugins_cannot_route_service_calls_to_palette() {
    let host = TestHost::default();
    let provider_wasm = palette_wasm(&[serve_both_step()], &encoded!(PALETTE_MANIFEST_V1));
    let palette = plugin_palette_in(&host, &provider_wasm, &empty_settings(), FUEL, 1).unwrap();
    let (_node, caller_link) =
        plugin_node_in(&host, &caller_wasm(), &empty_settings(), FUEL).unwrap();

    let _unreached = host.bus.deliver();
    assert!(
        !palette.has_work(),
        "neither plugin service call reached the palette instance"
    );
    assert!(
        caller_link.has_results(),
        "both plugin calls failed at delivery because no graph node serves them"
    );
}

/// Whether the host probes the module with an `Init` request before the main step (as
/// [`PluginCatalog::open`](achart_host::PluginCatalog::open) does).
#[derive(Clone, Copy)]
enum InitProbe {
    None,
    Init,
}

fn store_on_init_wasm(tag: u8, key: &str, value: &[u8], probe: InitProbe) -> Vec<u8> {
    let mut steps = Vec::new();
    if matches!(probe, InitProbe::Init) {
        steps.push(Step {
            expected_tag: 0,
            host_calls: Vec::new(),
            response: Some(no_ports()),
        });
    }
    steps.push(Step {
        expected_tag: tag,
        host_calls: vec![(
            encode_req(&HostRequest::StorageSet { key, value }),
            Expect::Pending,
        )],
        response: Some(no_ports()),
    });
    palette_wasm(&steps, &encoded!(PALETTE_MANIFEST_V1))
}

#[test]
fn wasmtime_palette_store_is_isolated_from_node_and_catalog() {
    let host = TestHost::default();
    let node_wasm = store_on_init_wasm(0, "origin", b"node", InitProbe::None);
    let (_node, _link) = plugin_node_in(&host, &node_wasm, &empty_settings(), FUEL).unwrap();

    let catalog_wasm = store_on_init_wasm(17, "origin", b"catalog", InitProbe::Init);
    let _catalog = plugin_catalog_in(&host, &catalog_wasm, &empty_settings(), FUEL, 1).unwrap();

    let v1_wasm = store_on_init_wasm(18, "recent_query", b"private", InitProbe::None);
    let _p1 = plugin_palette_in(&host, &v1_wasm, &empty_settings(), FUEL, 1).unwrap();
    assert_eq!(
        host.storage.borrow().get(PLUGIN, "origin"),
        Some(b"node".as_slice()),
        "node store holds node data"
    );
    assert_eq!(
        host.catalog_storage.borrow().get(PLUGIN, "origin"),
        Some(b"catalog".as_slice()),
        "catalog store holds catalog data"
    );
    assert_eq!(
        host.palette_storage
            .borrow()
            .backend()
            .get(PLUGIN, "recent_query"),
        Some(b"private".as_slice()),
        "palette store holds palette data"
    );
    assert_eq!(
        host.palette_storage
            .borrow()
            .backend()
            .get(PLUGIN, "origin"),
        None,
        "node and catalog keys are invisible in palette store"
    );
}

#[test]
fn wasmtime_palette_store_clears_when_module_changes() {
    let host = TestHost::default();
    let v1_wasm = palette_wasm(
        &[Step {
            expected_tag: 18,
            host_calls: vec![(
                encode_req(&HostRequest::StorageSet {
                    key: "recent_query",
                    value: b"private",
                }),
                Expect::Pending,
            )],
            response: Some(no_ports()),
        }],
        &encoded!(PALETTE_MANIFEST_V1),
    );
    let _p1 = plugin_palette_in(&host, &v1_wasm, &empty_settings(), FUEL, 1).unwrap();
    // Reopening the identical module keeps its palette store intact.
    let _p1_again = plugin_palette_in(&host, &v1_wasm, &empty_settings(), FUEL, 2).unwrap();
    assert_eq!(
        host.palette_storage
            .borrow()
            .backend()
            .get(PLUGIN, "recent_query"),
        Some(b"private".as_slice()),
        "same module preserves palette store"
    );

    // Upgrading to v2 (asking for a new network host) clears the palette store.
    let v2_wasm = palette_wasm(
        &[Step {
            expected_tag: 18,
            host_calls: vec![(encode_req(&HostRequest::StorageKeys), Expect::Pending)],
            response: Some(no_ports()),
        }],
        &encoded!(PALETTE_MANIFEST_V2),
    );
    let _p2 = plugin_palette_in(&host, &v2_wasm, &empty_settings(), FUEL, 3).unwrap();
    assert_eq!(
        host.palette_storage.borrow().backend().keys(PLUGIN),
        Vec::<String>::new(),
        "upgraded module finds an empty palette store"
    );
}

fn licence_test_wasm() -> Vec<u8> {
    let http = HostRequest::Http {
        method: HttpMethod::Get,
        url: "https://api.example.com/ask",
        headers: Vec::new(),
        body: &[],
        secrets: Vec::new(),
    };
    let search_answer = SearchAnswer::Rows(Vec::new()).encode().unwrap();
    let ask_answer = AskAnswer::Answer {
        text: "Local analysis".into(),
        plan: None,
    }
    .encode()
    .unwrap();
    palette_wasm(
        &[
            serve_both_step(),
            Step {
                expected_tag: 1,
                host_calls: vec![
                    (encode_req(&http), Expect::Pending),
                    (
                        encode_req(&HostRequest::Respond {
                            request: 0,
                            response: &search_answer,
                        }),
                        Expect::Done,
                    ),
                ],
                response: Some(empty_changes(2)),
            },
            Step {
                expected_tag: 1,
                host_calls: vec![
                    (encode_req(&http), Expect::Denied),
                    (
                        encode_req(&HostRequest::Respond {
                            request: 1,
                            response: &ask_answer,
                        }),
                        Expect::Done,
                    ),
                ],
                response: Some(empty_changes(3)),
            },
        ],
        &encoded!(PALETTE_MANIFEST_V1),
    )
}

fn ask_with_rows_bytes() -> Vec<u8> {
    let rows = Dataset::new(
        vec![Column::new("close", ColumnValues::F64(vec![100.0]))],
        None,
    )
    .unwrap();
    AskRequest {
        question: "Analyze".into(),
        context: Some(ChartContext {
            symbol: "BTC".into(),
            timeframe: "1h".into(),
            visible: None,
            nodes: Vec::new(),
            rows: Some(rows),
        }),
        thread: 1,
    }
    .encode()
    .unwrap()
}

#[test]
fn wasmtime_ask_licence_joins_palette_record_and_blocks_network() {
    let host = TestHost::default();
    host.net.borrow_mut().respond(
        "https://api.example.com/ask",
        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: b"ok".to_vec(),
        }),
    );
    let wasm = licence_test_wasm();
    let mut palette = plugin_palette_in(&host, &wasm, &empty_settings(), FUEL, 1).unwrap();

    let search_req = SearchRequest {
        query: "x".into(),
        scope: None,
        limit: 5,
    }
    .encode()
    .unwrap();
    let search_reply = host
        .bus
        .call_palette(PLUGIN, SEARCH_SERVICE, search_req, Licence::default())
        .unwrap();
    step_palette(&host, &mut palette, 1).unwrap();
    assert_eq!(
        search_reply.take().unwrap().unwrap().licence,
        Licence::default(),
        "search answer has unrestricted licence"
    );
    assert_eq!(host.net.borrow_mut().sent().len(), 1, "first HTTP sent");

    let forbidden = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Forbidden,
    };
    let ask_reply = host
        .bus
        .call_palette(PLUGIN, ASK_SERVICE, ask_with_rows_bytes(), forbidden)
        .unwrap();
    step_palette(&host, &mut palette, 2).unwrap();

    assert_eq!(
        palette.link().received_licence(),
        forbidden,
        "Ask licence joined the instance's record"
    );
    assert_eq!(
        ask_reply.take().unwrap().unwrap().licence,
        forbidden,
        "Ask answer carries the restricted licence"
    );
    assert_eq!(
        host.net.borrow_mut().sent().len(),
        1,
        "no second HTTP sent after redistribution was forbidden"
    );
}

#[test]
fn wasmtime_non_providers_and_wrong_versions_are_refused() {
    const V02: StaticServices = StaticServices {
        provides: &[StaticProvided {
            name: SEARCH_SERVICE,
            version: "0.2.0",
        }],
        needs: &[],
    };
    const ASK_V01: StaticServices = StaticServices {
        provides: &[StaticProvided {
            name: ASK_SERVICE,
            version: "0.1.0",
        }],
        needs: &[],
    };
    const V11: StaticServices = StaticServices {
        provides: &[StaticProvided {
            name: ASK_SERVICE,
            version: "1.1.0",
        }],
        needs: &[],
    };
    let sma = crate::build_plugin!("achart-plugin-sma").unwrap();
    let sma_settings = Settings::new()
        .with("period", 3_i64)
        .with("column", "close")
        .encode()
        .unwrap();
    let err = plugin_palette_in(&TestHost::default(), &sma, &sma_settings, FUEL, 1).unwrap_err();
    assert_eq!(
        err.message, "`achart.sma` provides neither `palette.search` nor `palette.ask`",
        "non-provider refused"
    );

    let manifest = PALETTE_MANIFEST_V1
        .encode::<{ PALETTE_MANIFEST_V1.encoded_len() }>()
        .unwrap();
    let unsupported_msg = "`test.palette` provides no supported version of `palette.search` \
                           (expected ^0.1) or `palette.ask` (expected ^0.2)";
    for (label, services) in [
        (
            "0.2.0",
            V02.encode::<{ V02.encoded_len() }>().unwrap().to_vec(),
        ),
        (
            "1.1.0",
            V11.encode::<{ V11.encoded_len() }>().unwrap().to_vec(),
        ),
        (
            "ask 0.1.0, from before the plugin command step",
            ASK_V01
                .encode::<{ ASK_V01.encoded_len() }>()
                .unwrap()
                .to_vec(),
        ),
    ] {
        let wasm = attach_sections(&build_wasm(&[]), &manifest, &services, None);
        let err =
            plugin_palette_in(&TestHost::default(), &wasm, &empty_settings(), FUEL, 1).unwrap_err();
        assert_eq!(err.message, unsupported_msg, "refused {label}");
    }
}

#[test]
fn wasmtime_search_only_and_ask_only_providers_both_open() {
    const SEARCH_ONLY: StaticServices = StaticServices {
        provides: &[StaticProvided {
            name: SEARCH_SERVICE,
            version: SEARCH_VERSION,
        }],
        needs: &[],
    };
    const ASK_ONLY: StaticServices = StaticServices {
        provides: &[StaticProvided {
            name: ASK_SERVICE,
            version: ASK_VERSION,
        }],
        needs: &[],
    };
    let manifest = PALETTE_MANIFEST_V1
        .encode::<{ PALETTE_MANIFEST_V1.encoded_len() }>()
        .unwrap();
    let base = build_wasm(&[Step {
        expected_tag: 18,
        host_calls: Vec::new(),
        response: Some(no_ports()),
    }]);
    for (label, services) in [
        (
            "search only",
            SEARCH_ONLY
                .encode::<{ SEARCH_ONLY.encoded_len() }>()
                .unwrap()
                .to_vec(),
        ),
        (
            "ask only",
            ASK_ONLY
                .encode::<{ ASK_ONLY.encoded_len() }>()
                .unwrap()
                .to_vec(),
        ),
    ] {
        let wasm = attach_sections(&base, &manifest, &services, None);
        let opened = plugin_palette_in(&TestHost::default(), &wasm, &empty_settings(), FUEL, 1);
        assert!(opened.is_ok(), "{label}: {opened:?}");
    }
}

#[test]
fn wasmtime_palette_ports_and_traps_are_handled() {
    let with_port = Response::Ports {
        inputs: Vec::new(),
        outputs: vec![Schema {
            columns: vec![ColumnSpec::new("close", ColumnType::F64)],
            key: None,
            tags: Vec::new(),
        }],
        optional_inputs: Vec::new(),
    }
    .encode()
    .unwrap();
    let port_wasm = palette_wasm(
        &[Step {
            expected_tag: 18,
            host_calls: Vec::new(),
            response: Some(with_port),
        }],
        &encoded!(PALETTE_MANIFEST_V1),
    );
    let err = plugin_palette_in(&TestHost::default(), &port_wasm, &empty_settings(), FUEL, 1)
        .unwrap_err();
    assert_eq!(
        err.message, "a palette instance has no ports, but the plugin declared some",
        "ports refused"
    );

    let trap_wasm = palette_wasm(
        &[
            serve_both_step(),
            Step {
                expected_tag: 1,
                host_calls: Vec::new(),
                response: None,
            },
        ],
        &encoded!(PALETTE_MANIFEST_V1),
    );
    let host = TestHost::default();
    let mut palette = plugin_palette_in(&host, &trap_wasm, &empty_settings(), FUEL, 1).unwrap();
    let reply = host
        .bus
        .call_palette(PLUGIN, SEARCH_SERVICE, b"q".to_vec(), Licence::default())
        .unwrap();
    let error = step_palette(&host, &mut palette, 1).unwrap_err();
    assert!(error.contains("trapped"), "trap error: {error}");
    assert_eq!(
        reply.take(),
        Some(Err(HostError {
            kind: ErrorKind::Failed,
            message: format!("the palette instance failed: {error}"),
        })),
        "pending request fails with trap reason"
    );
    assert!(!palette.has_work(), "failed palette waits for nothing");
}
