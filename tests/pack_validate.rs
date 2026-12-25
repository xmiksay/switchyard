//! `pack::validate`'s refusals that need no database — split out of `tests/pack_roundtrip.rs` to
//! keep that file under the 400-line cap.

use std::collections::{BTreeMap, BTreeSet};

use switchyard::pack::{self, Pack};

#[test]
fn validation_reports_multiple_independent_failures_at_once() {
    let pack = Pack {
        version: 999, // failure #1: unsupported version
        services: BTreeMap::new(),
        api_calls: BTreeMap::new(),
        instances: BTreeMap::new(),
        scripts: BTreeMap::new(),
        commands: BTreeMap::new(),
        skills: Default::default(),
        agents: Default::default(),
        endpoints: BTreeMap::from([(
            "ep-bad".to_owned(),
            switchyard::pack::PackEndpoint {
                // failure #2: an item this pack never declares
                items: vec![switchyard::pack::PackEndpointItem::Instance(
                    "ghost".to_owned(),
                )],
                write_ceiling: "read".to_owned(),
                budgets: Default::default(),
                instructions: None,
                enabled: true,
                // failure #3: alias target this pack never declares
                aliases: BTreeMap::from([(
                    "renamed".to_owned(),
                    switchyard::pack::PackAliasTarget::Script("ghost-script".to_owned()),
                )]),
                v1: Default::default(),
            },
        )]),
        tags: BTreeSet::from(["orphaned-tag".to_owned()]), // failure #4: tag vocabulary mismatch
    };
    let errors = pack::validate(&pack).unwrap_err();
    assert!(
        errors.len() >= 3,
        "expected several independent failures, got {errors:?}"
    );
}

/// A pack carries no auth providers to smuggle a credential-shaped value through any more (see
/// `pack`'s own module doc) — the heuristic still has to catch one pasted into a field a pack
/// author fully controls, like a service's own default headers.
#[test]
fn a_credential_shaped_value_is_rejected() {
    let text = std::fs::read_to_string("examples/demo.pack.yaml").expect("demo pack readable");
    let mut demo: Pack = serde_norway::from_str(&text).expect("demo pack parses");
    demo.services
        .get_mut("demo-api")
        .unwrap()
        .default_headers
        .insert(
            "X-Leaky".to_owned(),
            // A live-looking token where an ordinary header value belongs.
            "ghp_aBcDeFgHiJkLmNoPqRsT1234567890".to_owned(),
        );
    let errors = pack::validate(&demo).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|e| matches!(e, pack::ValidationError::Credential { .. }))
    );
}
