//! Coverage-guided check of which folders a plugin may read from or be
//! handed (`bookclerk-config::FolderRules`), over any set of protected
//! folders, holes and files directories. The oracle in
//! `fuzz/oracles/folder_rules.rs` is shared with the replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/folder_rules.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
