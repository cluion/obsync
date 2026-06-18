use std::env;

fn main() {
    // The git tag is the single source of truth for released builds, which set
    // OBSYNC_VERSION in the release workflow. Local and dev builds fall back to
    // the Cargo.toml version.
    let version = env::var("OBSYNC_VERSION")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    println!("cargo::rustc-env=OBSYNC_PKG_VERSION={version}");
    println!("cargo::rerun-if-env-changed=OBSYNC_VERSION");
}
