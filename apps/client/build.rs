fn main() {
    println!("cargo::rustc-env=OBSYNC_PKG_VERSION={}", env!("CARGO_PKG_VERSION"));
}
