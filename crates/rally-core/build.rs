fn main() {
    // Test fixtures in this crate author their own project config (`rally.json`
    // agents/providers/timezone in tempdirs), so they are owner-authored and
    // opt in to workspace trust the same way rally-backend's harness does
    // (`RALLY_WORKSPACE_TRUST=1` in its tests/common). rally-core has no shared
    // test harness — each tests/*.rs builds its own app — so the opt-in is set
    // here: cargo passes `rustc-env` to this package's test binaries at run
    // time. It does not reach dependents (the rally binary is unaffected), and
    // a test that exercises the untrusted path must remove the variable again,
    // like rally-backend's workspace_trust_bench.rs does.
    println!("cargo:rustc-env=RALLY_WORKSPACE_TRUST=1");
}
