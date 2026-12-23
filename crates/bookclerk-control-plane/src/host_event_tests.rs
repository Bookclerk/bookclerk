//! The host's event names are listed where they are published, where
//! manifests are checked, and in both SDKs' own checks.

use bookclerk_library::host_events;
use bookclerk_plugin_manifest::HOST_EVENT_TYPES;

/// The names in the `HOST_EVENT_TYPES` list of an SDK source file, sorted.
fn listed_in(source: &str) -> Vec<String> {
    let (_, list) = source
        .split_once("HOST_EVENT_TYPES")
        .expect("the file declares the list");
    let (list, _) = list.split_once(')').expect("the list ends");
    let mut names: Vec<String> = list
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect();
    names.sort();
    names
}

#[test]
fn every_list_of_host_events_names_the_same_ones() {
    assert_eq!(host_events::ALL, HOST_EVENT_TYPES);
    let mut expected: Vec<String> = HOST_EVENT_TYPES.map(str::to_owned).to_vec();
    expected.sort();
    for path in [
        "packages/plugin-sdk/src/tools/validate.ts",
        "packages/plugin-sdk-python/src/bookclerk_plugin_sdk/tools.py",
    ] {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path);
        let source = std::fs::read_to_string(&file).expect("the SDK's source");
        assert_eq!(listed_in(&source), expected, "{path}");
    }
}
