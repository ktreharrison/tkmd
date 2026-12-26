//! Round 8 bug-bash probe for issue #31 (not shipped as a real entry point): does ANY `tk*.exe`
//! process on windows-latest overflow its stack, even one that never touches `Cli::parse()` /
//! the `tkmd` lib crate at all? If this trivial binary passes on windows-latest while `tk --help`
//! still fails, the overflow is specific to building/parsing the derived `Cli`/`Commands` clap
//! tree, not to process startup, the Rust runtime, or this crate's other dependencies.
fn main() {
    println!("probe ok");
}
