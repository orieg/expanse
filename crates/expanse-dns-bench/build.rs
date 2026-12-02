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

    if std::env::var_os("CARGO_FEATURE_BIND").is_some() {
        build_bind(&manifest);
    }
    println!("cargo:rerun-if-changed=build.rs");
}

/// Compiles the `bind_qp` shim against the BIND build that
/// `docs/benchmarks/dns_names/scripts/fetch_bind.sh` left, and links its
/// libisc and libdns. `EXPANSE_BIND_ENV` names that script's `bind.env`.
///
/// Fails loud when the variable or anything it names is missing: the feature
/// has no fallback and must not build without the competitor.
fn build_bind(manifest: &std::path::Path) {
    println!("cargo:rerun-if-env-changed=EXPANSE_BIND_ENV");
    println!("cargo:rerun-if-changed=c/bind_shim.c");
    let env_path = std::env::var("EXPANSE_BIND_ENV").unwrap_or_else(|_| {
        panic!(
            "the `bind` feature needs EXPANSE_BIND_ENV: the `bind.env` written by\n\
             \n    docs/benchmarks/dns_names/scripts/fetch_bind.sh <dest-dir>\n"
        )
    });
    let text = std::fs::read_to_string(&env_path)
        .unwrap_or_else(|e| panic!("cannot read EXPANSE_BIND_ENV={env_path}: {e}"));
    let get = |key: &str| -> String {
        text.lines()
            .find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
            .unwrap_or_else(|| panic!("{env_path} has no {key}"))
            .to_string()
    };
    let src = PathBuf::from(get("BIND_SRC"));
    let sysroot = PathBuf::from(get("BIND_SYSROOT_INCLUDE"));
    let multiarch = get("BIND_MULTIARCH");
    let libs = [get("BIND_DNS_SO"), get("BIND_ISC_SO")].map(PathBuf::from);
    for p in libs.iter().chain([&src.join("lib/dns/include/dns/qp.h")]) {
        assert!(
            p.exists(),
            "{} is missing; re-run fetch_bind.sh",
            p.display()
        );
    }

    cc::Build::new()
        .std("gnu11")
        .opt_level(3)
        .include(&src) // config.h
        .include(src.join("lib/isc/include"))
        .include(src.join("lib/dns/include"))
        .include(&sysroot)
        .include(sysroot.join(&multiarch))
        .flag("-include")
        .flag("config.h")
        .flag("-pthread")
        .file(manifest.join("c/bind_shim.c"))
        .warnings(false)
        .compile("bind_qp_shim");

    // The libraries are libtool builds under the fetch directory, never
    // installed: link them by path and record where the loader finds them.
    for lib in &libs {
        let dir = lib.parent().expect("library directory");
        let stem = lib
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("library name");
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!(
            "cargo:rustc-link-lib=dylib={}",
            stem.trim_start_matches("lib")
        );
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", dir.display());
    }
    // liburcu's reader primitives are inline in its headers and call into
    // the library, which the host has as a runtime file only.
    println!("cargo:rustc-link-arg=-Wl,--no-as-needed");
    println!("cargo:rustc-link-arg=-l:liburcu.so.8");
    println!("cargo:rustc-link-arg=-l:liburcu-common.so.8");
    println!("cargo:rustc-link-arg=-Wl,--as-needed");
}
