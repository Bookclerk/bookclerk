//! Compile plugin Cap'n Proto schemas into Rust (Cap'n Proto RPC interfaces).
//!
//! The schemas stay in `bookclerk-plugin-abi/schema/`, the path the SDK
//! generators, docs and CI name, so this crate reads them from next door.

// Pre-existing sites, grandfathered until fixed: https://github.com/Bookclerk/bookclerk/issues/284
#![allow(clippy::expect_used)]

fn main() {
    println!("cargo:rerun-if-changed=../bookclerk-plugin-abi/schema/plugin.capnp");
    println!("cargo:rerun-if-changed=../bookclerk-plugin-abi/schema/plugin_host.capnp");
    capnpc::CompilerCommand::new()
        .src_prefix("../bookclerk-plugin-abi/schema")
        .file("../bookclerk-plugin-abi/schema/plugin.capnp")
        .file("../bookclerk-plugin-abi/schema/plugin_host.capnp")
        .run()
        .expect("compile plugin capnp schemas");
}
