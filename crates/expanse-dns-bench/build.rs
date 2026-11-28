use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let knot = manifest.join("../../third_party/knot/src");

    // Fail loud, never build without the competitor (AGENTS.md §8.1).
    if !knot.join("contrib/qp-trie/trie.c").exists() {
        panic!(
            "Knot DNS sources are missing at {}\n\
             The submodule is not initialised. Run:\n\
             \n    git submodule update --init --depth 1 third_party/knot\n\n\
             This crate has no fallback path and must not build without them.",
            knot.display()
        );
    }

    // Knot's trie and the allocator helpers it calls, unmodified, plus the
    // shim. `-O3` with assertions off; no `-march`, so the C arm and the Rust
    // arms share the toolchain's default ISA level (METHODOLOGY A3.2).
    cc::Build::new()
        .std("gnu11")
        .opt_level(3)
        .define("NDEBUG", None)
        .include(&knot)
        .file(knot.join("contrib/qp-trie/trie.c"))
        .file(knot.join("contrib/mempattern.c"))
        .file(knot.join("contrib/ucw/mempool.c"))
        .file(manifest.join("c/knot_shim.c"))
        .warnings(false)
        .compile("knot_qp");
    println!("cargo:rerun-if-changed=c/knot_shim.c");
    println!("cargo:rerun-if-changed=build.rs");
}
