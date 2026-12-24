//! `Manifest::decode` on any bytes: the contents of a plugin's `achart.manifest` section
//! (ADR 0012). Only the SDK's `const` encoder writes manifests, so there is no round trip; the
//! target checks what a decoded manifest promises.

#![no_main]

use achart_abi::Manifest;
use achart_abi::manifest::{valid_author, valid_id, valid_name, valid_summary};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|bytes: &[u8]| {
    let Ok(manifest) = Manifest::decode(bytes) else {
        return;
    };
    assert!(valid_id(&manifest.id), "a decoded id is valid");
    assert!(
        !manifest.version.is_empty(),
        "a decoded version isn't empty"
    );
    assert!(!manifest.roles.is_empty(), "a decoded manifest has a role");
    if let Some(name) = &manifest.name {
        assert!(valid_name(name), "a decoded display name is valid");
        assert_eq!(
            manifest.display_name(),
            name.as_str(),
            "display_name returns the declared name"
        );
    } else {
        assert_eq!(
            manifest.display_name(),
            manifest.id.as_str(),
            "display_name falls back to the id"
        );
    }
    if let Some(icon) = &manifest.icon {
        assert!(valid_id(icon), "a decoded icon's name is valid");
    }
    if let Some(author) = &manifest.author {
        assert!(valid_author(author), "a decoded author is valid");
    }
    if let Some(summary) = &manifest.summary {
        assert!(valid_summary(summary), "a decoded summary is valid");
    }
});
