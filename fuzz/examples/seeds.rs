//! Writes the seed corpus, `fuzz/corpus/<target>/<name>`, from messages like the ones in the
//! crates' tests. Run it from `fuzz/` with `cargo run --example seeds` after a layout change.

use std::fs;
use std::path::Path;

use achart_abi::manifest::{Orders, Role, SECTION, StaticManifest, StaticPermission};
use achart_abi::{CallResult, ErrorKind, HostError, Request, Response, Settings};
use achart_core::{
    Change, Column, ColumnMeta, ColumnSpec, ColumnType, ColumnValues, Dataset, Licence,
    LicenceRule, Precision, Rng, Schema, StrValues, Timestamp, Unit, Validity,
};

type Seeds = Vec<(&'static str, Vec<u8>)>;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("corpus");
    let manifests = manifests();
    let targets: [(&str, Seeds); 6] = [
        ("request", requests()?),
        ("response", responses()?),
        ("settings", settings()?),
        ("module_manifest", modules(&manifests)),
        ("manifest", manifests),
        ("plugin_memory", plugin_memory()),
    ];
    for (target, seeds) in targets {
        let dir = corpus.join(target);
        fs::create_dir_all(&dir)?;
        for (name, bytes) in seeds {
            fs::write(dir.join(name), bytes)?;
        }
    }
    Ok(())
}

fn requests() -> Result<Seeds, Box<dyn std::error::Error>> {
    let init = Request::Init {
        abi_version: achart_abi::ABI_VERSION,
        settings: sma_settings().encode()?,
        orders: Some(Orders::Live),
    };
    let update = Request::Update {
        now: Timestamp(-60_000),
        starting_over: true,
        rng: Rng::new(3),
        inputs: vec![vec![Change::Reset(closes(&[1.0, 2.0])?)], Vec::new()],
        results: Vec::new(),
    };
    let revise = Request::Update {
        now: Timestamp(i64::MAX),
        starting_over: false,
        rng: Rng::new(4),
        inputs: vec![vec![
            Change::Revise {
                rows: 0..1,
                with: closes(&[f64::NAN])?,
            },
            Change::Append(every_type()?),
        ]],
        results: vec![
            CallResult {
                id: 1,
                outcome: Ok(b"value".to_vec()),
            },
            CallResult {
                id: 2,
                outcome: Err(HostError {
                    kind: ErrorKind::Denied,
                    message: "refused".into(),
                }),
            },
        ],
    };
    let outputs_for = Request::OutputsFor {
        inputs: vec![every_type()?.schema(), orders_schema()],
    };
    Ok(vec![
        ("init", init.encode()?),
        ("update", update.encode()?),
        ("revise", revise.encode()?),
        ("outputs_for", outputs_for.encode()?),
    ])
}

fn responses() -> Result<Seeds, Box<dyn std::error::Error>> {
    let ports = Response::Ports {
        inputs: vec![orders_schema()],
        outputs: vec![every_type()?.schema()],
    };
    let changes = Response::Changes {
        outputs: vec![
            vec![
                Change::Append(closes(&[3.0])?),
                Change::UpdateLast(closes(&[4.0])?),
            ],
            vec![Change::Reset(every_type()?)],
        ],
        rng: Rng::new(5),
    };
    let error = Response::Error("the period must be positive".into());
    let outputs = Response::Outputs(vec![every_type()?.schema(), orders_schema()]);
    Ok(vec![
        ("ports", ports.encode()?),
        ("changes", changes.encode()?),
        ("error", error.encode()?),
        ("outputs", outputs.encode()?),
    ])
}

/// A schema keyed by time, with both order tags.
fn orders_schema() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("close", ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: vec!["orders".into(), "orders-live".into()],
    }
}

fn settings() -> Result<Seeds, Box<dyn std::error::Error>> {
    let every_type = Settings::new()
        .with("on", true)
        .with("period", -3_i64)
        .with("big", i64::MAX)
        .with("start", 1.5)
        .with("column", "close");
    Ok(vec![
        ("sma", sma_settings().encode()?),
        ("every_type", every_type.encode()?),
    ])
}

fn manifests() -> Seeds {
    const SMA: StaticManifest = StaticManifest {
        id: "achart.sma",
        version: "0.1.0",
        roles: &[Role::Compute],
        permissions: &[],
    };
    const EVERY_PERMISSION: StaticManifest = StaticManifest {
        permissions: &[
            StaticPermission::Net(&["api.example.com", "ws.example.com"]),
            StaticPermission::Storage,
            StaticPermission::Secrets(&["api-key"]),
            StaticPermission::Orders(Orders::Live),
            StaticPermission::ReadGraph,
            StaticPermission::Notify,
            StaticPermission::Clipboard,
            StaticPermission::FilesPick,
            StaticPermission::Bus {
                publish: &["alert"],
                subscribe: &["selection"],
            },
            StaticPermission::UserHosts,
        ],
        roles: &[Role::Compute, Role::Sink],
        ..SMA
    };
    const SMA_BYTES: [u8; SMA.encoded_len()] = match SMA.encode() {
        Ok(bytes) => bytes,
        Err(message) => panic!("{}", message),
    };
    const EVERY_PERMISSION_BYTES: [u8; EVERY_PERMISSION.encoded_len()] =
        match EVERY_PERMISSION.encode() {
            Ok(bytes) => bytes,
            Err(message) => panic!("{}", message),
        };
    vec![
        ("sma", SMA_BYTES.to_vec()),
        ("every_permission", EVERY_PERMISSION_BYTES.to_vec()),
    ]
}

/// Minimal modules: the header, a type section, and the manifest in a custom section.
fn modules(manifests: &Seeds) -> Seeds {
    let names = ["sma", "every_permission"];
    names
        .into_iter()
        .zip(manifests)
        .map(|(name, (_, manifest))| {
            let mut custom = leb128(SECTION.len());
            custom.extend_from_slice(SECTION.as_bytes());
            custom.extend_from_slice(manifest);
            let mut module = b"\0asm\x01\0\0\0".to_vec();
            module.extend(section(1, &[0]));
            module.extend(section(0, &custom));
            (name, module)
        })
        .collect()
}

/// A packed region, little-endian, then the memory it points into.
fn plugin_memory() -> Seeds {
    let region = |ptr: u32, len: u32| (u64::from(ptr) << 32) + u64::from(len);
    let with_memory = |packed: u64| {
        let mut bytes = packed.to_le_bytes().to_vec();
        bytes.extend_from_slice(b"hello, plugin");
        bytes
    };
    vec![
        ("inside", with_memory(region(7, 6))),
        ("empty", with_memory(region(0, 0))),
        ("past_the_end", with_memory(region(10, 4))),
        ("claims_4_gib", with_memory(region(0, u32::MAX))),
    ]
}

fn sma_settings() -> Settings {
    Settings::new()
        .with("period", 20_i64)
        .with("column", "close")
}

fn closes(values: &[f64]) -> Result<Dataset, Box<dyn std::error::Error>> {
    let times = (0..values.len())
        .map(|row| i64::try_from(row).map(Timestamp))
        .collect::<Result<_, _>>()?;
    Ok(Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(values.to_vec())),
        ],
        Some("time"),
    )?)
}

/// Three rows with a column of each type, two of them with a missing value and two with
/// metadata.
fn every_type() -> Result<Dataset, Box<dyn std::error::Error>> {
    let symbols = StrValues::from_strs(["BTC", "ETH", "BTC"]).ok_or("too many strs")?;
    Ok(Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(vec![Timestamp(1), Timestamp(2), Timestamp(3)]),
            ),
            Column::new("close", ColumnValues::F64(vec![1.5, -0.0, f64::INFINITY])).with_meta(
                ColumnMeta {
                    precision: Precision::Step(0.5),
                    unit: Unit::Label(String::from("USD")),
                    licence: Licence {
                        export: LicenceRule::Allowed,
                        redistribute: LicenceRule::Forbidden,
                    },
                },
            ),
            Column::with_validity(
                "volume",
                ColumnValues::I64(vec![10, 0, -1]),
                Validity::from_bools([true, false, true]),
            )
            .with_meta(ColumnMeta {
                precision: Precision::Decimals(1),
                unit: Unit::Percent,
                licence: Licence::default(),
            }),
            Column::with_validity(
                "symbol",
                ColumnValues::Str(symbols),
                Validity::from_bools([false, true, true]),
            ),
            Column::new("up", ColumnValues::Bool(vec![true, false, true])),
        ],
        Some("time"),
    )?)
}

fn section(id: u8, contents: &[u8]) -> Vec<u8> {
    let mut bytes = vec![id];
    bytes.extend(leb128(contents.len()));
    bytes.extend_from_slice(contents);
    bytes
}

fn leb128(mut value: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let low = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            bytes.push(low);
            return bytes;
        }
        bytes.push(low | 0x80);
    }
}
