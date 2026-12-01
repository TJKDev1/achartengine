use achart_abi::Manifest;
use achart_abi::manifest::{Role, StaticManifest};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{HEADER, read_manifest, read_u32};
use crate::PluginError;

const SMA: StaticManifest = StaticManifest {
    id: "achart.sma",
    version: "0.1.0",
    roles: &[Role::Compute],
    permissions: &[],
};

fn sma_bytes() -> Vec<u8> {
    SMA.encode::<{ SMA.encoded_len() }>().unwrap().to_vec()
}

/// A section with id `id` around `contents`. Every test section is shorter than 128 bytes, so
/// its size takes one byte.
fn section(id: u8, contents: &[u8]) -> Vec<u8> {
    let mut bytes = vec![id, u8::try_from(contents.len()).unwrap()];
    bytes.extend_from_slice(contents);
    bytes
}

fn custom(name: &str, payload: &[u8]) -> Vec<u8> {
    let mut contents = vec![u8::try_from(name.len()).unwrap()];
    contents.extend_from_slice(name.as_bytes());
    contents.extend_from_slice(payload);
    section(0, &contents)
}

fn module(sections: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = HEADER.to_vec();
    for section in sections {
        bytes.extend_from_slice(section);
    }
    bytes
}

fn invalid(wasm: &[u8]) -> String {
    match read_manifest(wasm) {
        Err(PluginError::InvalidModule(message)) => message,
        other => panic!("expected an invalid module, got {other:?}"),
    }
}

#[test]
fn the_manifest_is_found_among_other_sections() {
    let wasm = module(&[
        section(1, &[0x60, 0, 0]),
        custom("name", b"anything"),
        custom("achart.manifest", &sma_bytes()),
        section(10, &[0]),
    ]);
    assert_eq!(
        read_manifest(&wasm),
        Ok(Manifest {
            id: "achart.sma".into(),
            version: "0.1.0".into(),
            roles: vec![Role::Compute],
            permissions: Vec::new(),
        })
    );
}

#[test]
fn a_module_needs_exactly_one_manifest() {
    assert!(invalid(&module(&[custom("name", b"")])).contains("no achart.manifest"));
    let manifest = custom("achart.manifest", &sma_bytes());
    assert!(invalid(&module(&[manifest.clone(), manifest])).contains("two"));
}

#[test]
fn only_a_section_with_the_exact_name_counts() {
    let wasm = module(&[custom("achart.manifest2", &sma_bytes())]);
    assert!(invalid(&wasm).contains("no achart.manifest"));
}

#[test]
fn other_bytes_are_not_a_module() {
    assert!(invalid(b"").contains("not a WebAssembly"));
    // A component has the same magic and another version.
    assert!(invalid(b"\0asm\x0d\0\x01\0").contains("not a WebAssembly"));
}

#[test]
fn sections_must_fit_in_the_module() {
    let mut wasm = module(&[custom("achart.manifest", &sma_bytes())]);
    wasm.pop();
    assert!(invalid(&wasm).contains("past the end"));
    assert!(invalid(&module(&[vec![0]])).contains("size"), "no size");
    // A custom section whose name claims 9 bytes but holds 1.
    assert!(invalid(&module(&[section(0, &[9, b'a'])])).contains("name runs past"));
}

#[test]
fn a_manifest_that_doesnt_decode_says_why() {
    let message = invalid(&module(&[custom("achart.manifest", &[0x95, 2])]));
    assert!(message.contains("ABI version 2"), "{message}");
}

#[test]
fn leb128_reads_up_to_five_bytes() {
    assert_eq!(read_u32(&[0x05, 0xaa]), Some((5, &[0xaa][..])));
    assert_eq!(read_u32(&[0x80, 0x01]), Some((128, &[][..])));
    assert_eq!(read_u32(&[0xe5, 0x8e, 0x26]), Some((624_485, &[][..])));
    assert_eq!(
        read_u32(&[0xff, 0xff, 0xff, 0xff, 0x0f]),
        Some((u32::MAX, &[][..]))
    );
    assert_eq!(read_u32(&[0xff, 0xff, 0xff, 0xff, 0x1f]), None, "past u32");
    assert_eq!(
        read_u32(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x00]),
        None,
        "six bytes"
    );
    assert_eq!(read_u32(&[0x80]), None, "cut off");
    assert_eq!(read_u32(&[]), None, "empty");
}
