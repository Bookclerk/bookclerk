//! Coverage-guided admission of execute-many statements
//! (`DbStatement.parameterSets`) in `bookclerk-plugin-abi`: the shape and
//! type-template rules, the `maxParameterSets` cap and the guest SQL gate.
//! The oracle in `fuzz/oracles/execute_many_admission.rs` is shared with
//! the `bookclerk-plugin-abi` corpus replay test.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../oracles/execute_many_admission.rs"]
mod oracle;

fuzz_target!(|data: &[u8]| {
    oracle::check(data);
});
