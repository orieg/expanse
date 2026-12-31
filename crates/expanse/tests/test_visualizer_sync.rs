//! Automated sync test: validates that `docs/architecture_visualizer.html`
//! and `docs/visualizer_data.json` are bit-exact synchronized with the
//! compiled Rust codebase (`types.rs`, `set.rs`, `leaf.rs`, `instructions.rs`).
//!
//! If any geometry constant, promotion ceiling, or benchmark definition changes
//! in the Rust source code, this test will fail until the visualizer is updated.

#![cfg(not(miri))]

use expanse_trie::set::ROOT_LEAF_CAP;
use expanse_trie::types::{
    BITMAP_TO_UNCOMPRESSED_THRESHOLD, BRANCH_FANOUT, BRANCH_L3_CAP, BRANCH_L7_CAP,
    BRANCHB_TO_L7_DOWN, BRANCHU_TO_B_DOWN, CACHE_LINE, LEAF_CAP, LEAF1_CAP, LEAFB1_DOWN, MAX_LEVEL,
    RAW_ALIGN,
};
use std::fs;
use std::path::Path;

/// The `BranchU` demotion floor the documents publish. It is the compiled
/// floor, except under the diagnostic `ablation-one-digit-band` feature, which
/// compiles the one-digit band #1221 widened (AGENTS.md §2.7) while every
/// document describes the default: there the published value is the
/// default's derivation, and the compiled floor is pinned to the ablation's.
#[cfg(not(feature = "ablation-one-digit-band"))]
const PUBLISHED_BRANCHU_TO_B_DOWN: usize = BRANCHU_TO_B_DOWN;
#[cfg(feature = "ablation-one-digit-band")]
const PUBLISHED_BRANCHU_TO_B_DOWN: usize = BITMAP_TO_UNCOMPRESSED_THRESHOLD - 32;
#[cfg(feature = "ablation-one-digit-band")]
const _: () = assert!(BRANCHU_TO_B_DOWN == BITMAP_TO_UNCOMPRESSED_THRESHOLD - 1);

#[test]
fn test_visualizer_constants_sync() {
    // Locate the visualizer HTML and JSON files relative to CARGO_MANIFEST_DIR
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let repo_root = Path::new(manifest_dir)
        .parent()
        .and_then(|p| p.parent())
        .expect("failed to locate workspace root");

    let html_path = repo_root.join("docs").join("architecture_visualizer.html");
    let json_path = repo_root.join("docs").join("visualizer_data.json");

    assert!(
        html_path.exists(),
        "docs/architecture_visualizer.html must exist at {:?}",
        html_path
    );
    assert!(
        json_path.exists(),
        "docs/visualizer_data.json must exist at {:?}",
        json_path
    );

    let html_content =
        fs::read_to_string(&html_path).expect("failed to read docs/architecture_visualizer.html");
    let json_content =
        fs::read_to_string(&json_path).expect("failed to read docs/visualizer_data.json");

    // 1. Verify Rust constants match expected values
    assert_eq!(ROOT_LEAF_CAP, 31, "ROOT_LEAF_CAP should be 31");
    assert_eq!(BRANCH_L3_CAP, 3, "BRANCH_L3_CAP should be 3");
    assert_eq!(BRANCH_L7_CAP, 7, "BRANCH_L7_CAP should be 7");
    assert_eq!(BRANCHB_TO_L7_DOWN, 6, "BRANCHB_TO_L7_DOWN should be 6");
    assert_eq!(
        BITMAP_TO_UNCOMPRESSED_THRESHOLD, 192,
        "BITMAP_TO_UNCOMPRESSED_THRESHOLD should be 192"
    );
    assert_eq!(LEAF1_CAP, 25, "LEAF1_CAP should be 25");
    assert_eq!(LEAFB1_DOWN, 21, "LEAFB1_DOWN should be 21");
    assert_eq!(LEAF_CAP, 32, "LEAF_CAP should be 32");
    assert_eq!(MAX_LEVEL, 8, "MAX_LEVEL should be 8");
    assert_eq!(BRANCH_FANOUT, 256, "BRANCH_FANOUT should be 256");
    assert_eq!(CACHE_LINE, 64, "CACHE_LINE should be 64");
    assert_eq!(RAW_ALIGN, 16, "RAW_ALIGN should be 16");

    // 2. Verify HTML embeds all critical constants
    assert!(
        html_content.contains("ROOT_LEAF_CAP: 31")
            || html_content.contains("ROOT_LEAF_CAP = 31")
            || html_content.contains("pop <= 31")
            || html_content.contains("Pop ≤ 31"),
        "HTML visualizer must reference ROOT_LEAF_CAP (31)"
    );
    assert!(
        html_content.contains("BRANCH_L3_CAP")
            || html_content.contains("Branch L3/L7")
            || html_content.contains("Fanout 1..7"),
        "HTML visualizer must reference BRANCH_L3_CAP / BRANCH_L7_CAP"
    );
    assert!(
        html_content.contains("192") || html_content.contains("Branch U"),
        "HTML visualizer must reference uncompressed threshold (192)"
    );
    assert!(
        html_content.contains("BENCHMARK_DATA"),
        "HTML visualizer must contain BENCHMARK_DATA array"
    );
    assert!(
        html_content.contains("MEMORY_DATA"),
        "HTML visualizer must contain MEMORY_DATA array"
    );

    // 3. Verify JSON data file contains matching ladder definitions
    let json_val: serde_json::Value =
        serde_json::from_str(&json_content).expect("parse visualizer_data.json");
    let node_ladder = json_val
        .get("node_ladder")
        .and_then(|v| v.as_object())
        .expect("node_ladder object in visualizer_data.json");

    assert_eq!(
        node_ladder.get("ROOT_LEAF_CAP").and_then(|v| v.as_u64()),
        Some(ROOT_LEAF_CAP as u64)
    );
    assert_eq!(
        node_ladder.get("BRANCH_L3_CAP").and_then(|v| v.as_u64()),
        Some(BRANCH_L3_CAP as u64)
    );
    assert_eq!(
        node_ladder.get("BRANCH_L7_CAP").and_then(|v| v.as_u64()),
        Some(BRANCH_L7_CAP as u64)
    );
    assert_eq!(
        node_ladder
            .get("BRANCHB_TO_L7_DOWN")
            .and_then(|v| v.as_u64()),
        Some(BRANCHB_TO_L7_DOWN as u64)
    );
    assert_eq!(
        node_ladder.get("BRANCHB_UP").and_then(|v| v.as_u64()),
        Some(BITMAP_TO_UNCOMPRESSED_THRESHOLD as u64)
    );
    assert_eq!(
        node_ladder
            .get("BRANCHU_TO_B_DOWN")
            .and_then(|v| v.as_u64()),
        Some(PUBLISHED_BRANCHU_TO_B_DOWN as u64)
    );
    assert_eq!(
        node_ladder.get("LEAF1_CAP").and_then(|v| v.as_u64()),
        Some(LEAF1_CAP as u64)
    );
    assert_eq!(
        node_ladder.get("LEAFB1_DOWN").and_then(|v| v.as_u64()),
        Some(LEAFB1_DOWN as u64)
    );
    assert_eq!(
        node_ladder.get("LEAF_CAP").and_then(|v| v.as_u64()),
        Some(LEAF_CAP as u64)
    );
    assert_eq!(
        node_ladder.get("BRANCH_FANOUT").and_then(|v| v.as_u64()),
        Some(BRANCH_FANOUT as u64)
    );
    assert_eq!(
        node_ladder.get("MAX_LEVEL").and_then(|v| v.as_u64()),
        Some(MAX_LEVEL as u64)
    );

    assert_eq!(
        node_ladder.get("BRANCH_L2_CAP_32").and_then(|v| v.as_u64()),
        Some(expanse_trie::types32::BRANCH_L2_CAP_32 as u64)
    );
    assert_eq!(
        node_ladder.get("BRANCH_L6_CAP_32").and_then(|v| v.as_u64()),
        Some(expanse_trie::types32::BRANCH_L6_CAP_32 as u64)
    );
    assert_eq!(
        node_ladder
            .get("BRANCH_B_TO_UNCOMPRESSED_THRESHOLD_32")
            .and_then(|v| v.as_u64()),
        Some(expanse_trie::types32::BRANCH_B_TO_UNCOMPRESSED_THRESHOLD_32 as u64)
    );
    assert_eq!(
        node_ladder.get("BRANCH_U_DOWN_32").and_then(|v| v.as_u64()),
        Some(expanse_trie::types32::BRANCH_U_DOWN_32 as u64)
    );
    assert_eq!(
        node_ladder.get("BRANCH_B_DOWN_32").and_then(|v| v.as_u64()),
        Some(expanse_trie::types32::BRANCH_B_DOWN_32 as u64)
    );
    assert_eq!(
        node_ladder
            .get("BRANCH_L6_DOWN_32")
            .and_then(|v| v.as_u64()),
        Some(expanse_trie::types32::BRANCH_L6_DOWN_32 as u64)
    );
    assert_eq!(
        node_ladder.get("SET_LEAF_MAX_32").and_then(|v| v.as_u64()),
        Some(expanse_trie::types32::SET_LEAF_MAX_32 as u64)
    );
    assert_eq!(
        node_ladder
            .get("SET_BITMAP_ENTER_32")
            .and_then(|v| v.as_u64()),
        Some(expanse_trie::types32::SET_BITMAP_ENTER_32 as u64)
    );
    assert_eq!(
        node_ladder
            .get("SET_BITMAP_LEAVE_32")
            .and_then(|v| v.as_u64()),
        Some(expanse_trie::types32::SET_BITMAP_LEAVE_32 as u64)
    );
    assert_eq!(
        node_ladder.get("MAP_LEAF_MAX_32").and_then(|v| v.as_u64()),
        Some(expanse_trie::types32::MAP_LEAF_MAX_32 as u64)
    );
    assert_eq!(
        node_ladder
            .get("MAP_BITMAP_ENTER_32")
            .and_then(|v| v.as_u64()),
        Some(expanse_trie::types32::MAP_BITMAP_ENTER_32 as u64)
    );
    assert_eq!(
        node_ladder
            .get("MAP_BITMAP_LEAVE_32")
            .and_then(|v| v.as_u64()),
        Some(expanse_trie::types32::MAP_BITMAP_LEAVE_32 as u64)
    );

    let expected_keys = [
        "ROOT_LEAF_CAP",
        "BRANCH_L3_CAP",
        "BRANCH_L7_CAP",
        "BRANCHB_TO_L7_DOWN",
        "BRANCHB_UP",
        "BRANCHU_TO_B_DOWN",
        "LEAF1_CAP",
        "LEAFB1_DOWN",
        "LEAF_CAP",
        "BRANCH_FANOUT",
        "MAX_LEVEL",
        "BRANCH_L2_CAP_32",
        "BRANCH_L6_CAP_32",
        "BRANCH_B_TO_UNCOMPRESSED_THRESHOLD_32",
        "BRANCH_U_DOWN_32",
        "BRANCH_B_DOWN_32",
        "BRANCH_L6_DOWN_32",
        "SET_LEAF_MAX_32",
        "SET_BITMAP_ENTER_32",
        "SET_BITMAP_LEAVE_32",
        "MAP_LEAF_MAX_32",
        "MAP_BITMAP_ENTER_32",
        "MAP_BITMAP_LEAVE_32",
    ];
    for key in node_ladder.keys() {
        assert!(
            expected_keys.contains(&key.as_str()),
            "unexpected key {key} in node_ladder"
        );
    }

    // 4. Verify 32-bit embedded constants
    assert_eq!(expanse_trie::types32::MAX_LEVEL_32, 4);
    assert_eq!(expanse_trie::types32::CACHE_LINE_32, 32);
    assert_eq!(core::mem::size_of::<expanse_trie::types32::Edge32>(), 8);
    assert_eq!(expanse_trie::types32::BRANCH_L2_CAP_32, 2);
    assert_eq!(expanse_trie::types32::BRANCH_L6_CAP_32, 6);
    assert_eq!(
        expanse_trie::types32::BRANCH_B_TO_UNCOMPRESSED_THRESHOLD_32,
        192
    );
    assert_eq!(expanse_trie::types32::BRANCH_U_DOWN_32, 190);
    assert_eq!(expanse_trie::types32::BRANCH_B_DOWN_32, 5);
    assert_eq!(expanse_trie::types32::BRANCH_L6_DOWN_32, 1);
    assert_eq!(expanse_trie::types32::SET_LEAF_MAX_32, 24);
    assert_eq!(expanse_trie::types32::SET_BITMAP_ENTER_32, 64);
    assert_eq!(expanse_trie::types32::SET_BITMAP_LEAVE_32, 48);
    assert_eq!(expanse_trie::types32::MAP_LEAF_MAX_32, 16);
    assert_eq!(expanse_trie::types32::MAP_BITMAP_ENTER_32, 64);
    assert_eq!(expanse_trie::types32::MAP_BITMAP_LEAVE_32, 48);
    assert!(
        json_content.contains("embedded_32bit_benchmarks"),
        "JSON must contain embedded_32bit_benchmarks section"
    );
}

#[test]
fn test_benchmark_coverage_sync() {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let repo_root = Path::new(manifest_dir)
        .parent()
        .and_then(|p| p.parent())
        .expect("failed to locate workspace root");

    let benches_path = repo_root
        .join("crates")
        .join("expanse")
        .join("benches")
        .join("instructions.rs");
    let benches_content =
        fs::read_to_string(&benches_path).expect("failed to read benches/instructions.rs");

    let json_path = repo_root.join("docs").join("visualizer_data.json");
    let json_content =
        fs::read_to_string(&json_path).expect("failed to read docs/visualizer_data.json");

    let html_path = repo_root.join("docs").join("architecture_visualizer.html");
    let html_content =
        fs::read_to_string(&html_path).expect("failed to read docs/architecture_visualizer.html");

    // All library benchmark functions in instructions.rs must be accounted for in visualizer data
    let expected_benches = [
        "map_insert",
        "set_insert",
        "map_ins_slot",
        "map_get",
        "set_contains",
        "map_churn",
        "map_remove",
        "map_iterate",
        "map_nav",
    ];

    for bench in expected_benches {
        assert!(
            benches_content.contains(&format!("fn {bench}")),
            "benches/instructions.rs must contain function {bench}"
        );
        assert!(
            json_content.contains(bench),
            "docs/visualizer_data.json must include benchmark entries for {bench}"
        );
        assert!(
            html_content.contains(bench),
            "docs/architecture_visualizer.html must include benchmark entries for {bench}"
        );
    }

    // Verify Drop-In C-Compat ABI Benchmark coverage
    let expected_c_benches = [
        "judyl_get",
        "judy1_set",
        "judyl_insert",
        "judy1_test",
        "judyl_churn",
    ];
    for c_bench in expected_c_benches {
        assert!(
            json_content.contains(c_bench),
            "docs/visualizer_data.json must include C ABI benchmark entries for {c_bench}"
        );
        assert!(
            html_content.contains(c_bench),
            "docs/architecture_visualizer.html must include C ABI benchmark entries for {c_bench}"
        );
    }
    assert!(
        html_content.contains("STOCK_VS_EXPANSE_DATA"),
        "docs/architecture_visualizer.html must define STOCK_VS_EXPANSE_DATA"
    );
    assert!(
        html_content.contains("YCSB_BENCHMARKS_DATA"),
        "docs/architecture_visualizer.html must define YCSB_BENCHMARKS_DATA"
    );
    assert!(
        html_content.contains("LARGE_VALUE_BENCHMARKS_DATA"),
        "docs/architecture_visualizer.html must define LARGE_VALUE_BENCHMARKS_DATA"
    );
    assert!(
        json_content.contains("ycsb_benchmarks"),
        "docs/visualizer_data.json must contain ycsb_benchmarks"
    );
    assert!(
        json_content.contains("large_value_benchmarks"),
        "docs/visualizer_data.json must contain large_value_benchmarks"
    );
    assert!(
        json_content.contains("modern_architecture"),
        "docs/visualizer_data.json must contain modern_architecture"
    );
    assert!(
        html_content.contains("ValueSlot")
            && html_content.contains("BlobArena")
            && html_content.contains("Edge32")
            && html_content.contains("SyncExpanseMap"),
        "docs/architecture_visualizer.html must contain modern architecture sections"
    );
}

#[test]
fn test_visualizer_javascript_syntax() {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let repo_root = Path::new(manifest_dir)
        .parent()
        .and_then(|p| p.parent())
        .expect("failed to locate workspace root");

    let html_path = repo_root.join("docs").join("architecture_visualizer.html");
    let html_content =
        fs::read_to_string(&html_path).expect("failed to read docs/architecture_visualizer.html");

    // Extract all <script>...</script> blocks
    let mut scripts = Vec::new();
    let mut cursor = 0;
    while let Some(start_tag) = html_content[cursor..].find("<script") {
        let script_start = cursor + start_tag;
        let tag_end = match html_content[script_start..].find('>') {
            Some(pos) => script_start + pos + 1,
            None => break,
        };
        let script_end = match html_content[tag_end..].find("</script>") {
            Some(pos) => tag_end + pos,
            None => break,
        };
        let script_body = &html_content[tag_end..script_end];
        scripts.push(script_body);
        cursor = script_end + 9;
    }

    assert!(
        !scripts.is_empty(),
        "docs/architecture_visualizer.html must contain at least one <script> tag"
    );

    // 1. Rust-level parser checking comment and brace balances
    for (i, script) in scripts.iter().enumerate() {
        validate_js_structure(script, i);
    }

    // 2. If `node` is installed on PATH, execute `node -c` to verify with V8
    if std::process::Command::new("node")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        use std::io::Write;
        for (i, script) in scripts.iter().enumerate() {
            let mut child = std::process::Command::new("node")
                .arg("-c")
                .arg("-")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("spawn node");
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(script.as_bytes()).expect("write script");
            }
            let output = child.wait_with_output().expect("node exit");
            assert!(
                output.status.success(),
                "node -c failed on <script> #{i}:\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

/// Structural validator for JavaScript comments and delimiters
fn validate_js_structure(js: &str, script_idx: usize) {
    let chars: Vec<char> = js.chars().collect();
    let mut i = 0;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    let mut in_single_quote = false;
    let mut in_double_quote = false;
    let mut in_template_string = false;
    let mut brace_stack = Vec::new();

    while i < chars.len() {
        let ch = chars[i];
        let next_ch = if i + 1 < chars.len() {
            Some(chars[i + 1])
        } else {
            None
        };

        if in_line_comment {
            if ch == '\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }

        if in_block_comment {
            if ch == '*' && next_ch == Some('/') {
                in_block_comment = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }

        if in_single_quote {
            if ch == '\\' {
                i += 2;
                continue;
            }
            if ch == '\'' {
                in_single_quote = false;
            }
            i += 1;
            continue;
        }

        if in_double_quote {
            if ch == '\\' {
                i += 2;
                continue;
            }
            if ch == '"' {
                in_double_quote = false;
            }
            i += 1;
            continue;
        }

        if in_template_string {
            if ch == '\\' {
                i += 2;
                continue;
            }
            if ch == '`' {
                in_template_string = false;
            }
            i += 1;
            continue;
        }

        // Check comment starts
        if ch == '/' && next_ch == Some('/') {
            in_line_comment = true;
            i += 2;
            continue;
        }

        if ch == '/' && next_ch == Some('*') {
            in_block_comment = true;
            i += 2;
            continue;
        }

        // Check string starts
        if ch == '\'' {
            in_single_quote = true;
            i += 1;
            continue;
        }
        if ch == '"' {
            in_double_quote = true;
            i += 1;
            continue;
        }
        if ch == '`' {
            in_template_string = true;
            i += 1;
            continue;
        }

        // Check delimiters
        match ch {
            '{' | '(' | '[' => brace_stack.push(ch),
            '}' => {
                let last = brace_stack.pop();
                assert_eq!(
                    last,
                    Some('{'),
                    "Mismatched closing '}}' in script #{script_idx}"
                );
            }
            ')' => {
                let last = brace_stack.pop();
                assert_eq!(
                    last,
                    Some('('),
                    "Mismatched closing ')' in script #{script_idx}"
                );
            }
            ']' => {
                let last = brace_stack.pop();
                assert_eq!(
                    last,
                    Some('['),
                    "Mismatched closing ']' in script #{script_idx}"
                );
            }
            _ => {}
        }

        i += 1;
    }

    assert!(
        !in_block_comment,
        "Unclosed multi-line comment '/*' in <script> #{script_idx}"
    );
    assert!(
        !in_single_quote,
        "Unclosed single-quote string in <script> #{script_idx}"
    );
    assert!(
        !in_double_quote,
        "Unclosed double-quote string in <script> #{script_idx}"
    );
    assert!(
        !in_template_string,
        "Unclosed template literal '`' in <script> #{script_idx}"
    );
    assert!(
        brace_stack.is_empty(),
        "Unclosed delimiters in <script> #{script_idx}: {:?}",
        brace_stack
    );
}

// =====================================================================
// Issue #384: provenance & derivation gates for the published artifact.
//
// The original sync test covered only the Callgrind benchmark routines,
// which left `memory_budget`, `stock_vs_expanse`, `concurrency_scaling`,
// `embedded_32bit_benchmarks` and every hand-written `notes` string
// ungated -- that is why retracted figures survived the #371-#375
// remediation inside a committed, published artifact. These tests close
// the gap: every derived column is recomputed, every measured memory cell
// is recomputed from the engine itself, benchmark rows are checked against
// the real harness arms, the HTML's embedded fallback copy must parse
// equal to the JSON, and stamped narrative claims are rejected outright
// (AGENTS.md section 8.2).
// =====================================================================

#[cfg(not(feature = "ablation-leaf-class-10"))]
use expanse_trie::map::ExpanseMap;
use expanse_trie::node::Edge;
use expanse_trie::set::ExpanseSet;
use expanse_trie::types32::Edge32;
use expanse_trie::{ExpanseMap32, ExpanseSet32, Key32};
use serde_json::Value;

/// `crates/expanse/benches/instructions.rs::POP`.
const BENCH_POP: f64 = 50_000.0;

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("failed to locate workspace root")
        .to_path_buf()
}

fn load_json() -> Value {
    let path = repo_root().join("docs").join("visualizer_data.json");
    let text = fs::read_to_string(&path).expect("failed to read docs/visualizer_data.json");
    serde_json::from_str(&text).expect("docs/visualizer_data.json must be valid JSON")
}

fn load_html() -> String {
    fs::read_to_string(
        repo_root()
            .join("docs")
            .join("architecture_visualizer.html"),
    )
    .expect("failed to read docs/architecture_visualizer.html")
}

fn f(v: &Value, key: &str) -> f64 {
    v.get(key)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("missing or non-numeric field {key:?} in {v}"))
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("missing or non-string field {key:?} in {v}"))
}

fn round_to(x: f64, places: i32) -> f64 {
    let scale = 10f64.powi(places);
    (x * scale).round() / scale
}

/// The XorShift64 PRNG used by `crates/expanse/examples/bytes_per_key.rs`.
struct BudgetRng(u64);
impl BudgetRng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

/// Mirrors the key generators in `crates/expanse/examples/bytes_per_key.rs`.
/// If that example's distributions change, this diverges and the published
/// memory rows fail -- which is the point.
fn budget_keys(dist: &str, n: usize) -> Vec<u64> {
    let mut rng = BudgetRng(0x0DDB_1A5E_5EED_0001);
    let mut out = Vec::with_capacity(n);
    match dist {
        "sequential" => out.extend(0..n as u64),
        "random" => out.extend((0..n).map(|_| rng.next())),
        "clustered" => {
            let mut base = 0;
            for i in 0..n as u64 {
                if i % 256 == 0 {
                    base = rng.next() & !0xFF;
                }
                out.push(base + (i % 256));
            }
        }
        "clustered-wide" => {
            let mut base = 0;
            for i in 0..n as u64 {
                if i % 4096 == 0 {
                    base = rng.next() & !0xFFF;
                }
                out.push(base + (i % 4096));
            }
        }
        "sparse" => out.extend((0..n as u64).map(|i| i << 40)),
        other => panic!("unknown distribution {other}"),
    }
    out
}

// Only the default-layout memory pins call it (see `ablation-leaf-class-10`).
#[cfg(not(feature = "ablation-leaf-class-10"))]
fn bytes_per_key(dist: &str, pop: usize) -> (f64, f64) {
    let ks = budget_keys(dist, pop);
    let mut set = ExpanseSet::new();
    let mut map = ExpanseMap::new();
    for &k in &ks {
        set.insert(k);
        map.insert(k, !k);
    }
    (
        set.mem_used() as f64 / set.len().max(1) as f64,
        map.mem_used() as f64 / map.len().max(1) as f64,
    )
}

/// Extracts the balanced `[...]` / `{...}` literal that follows
/// `let <var> = ` in the visualizer HTML. The embedded fallback datasets are
/// emitted as verbatim JSON precisely so this test can parse and compare them.
fn extract_embedded_literal(html: &str, var: &str) -> Value {
    let needle = format!("\n  let {var} = ");
    let start = html
        .find(&needle)
        .unwrap_or_else(|| panic!("docs/architecture_visualizer.html must declare `let {var} =`"))
        + needle.len();
    let opener = html[start..].chars().next().expect("literal body");
    assert!(
        opener == '[' || opener == '{',
        "{var} literal must start with '[' or '{{', got {opener:?} -- the embedded \
         fallback datasets are generated from docs/visualizer_data.json and must \
         stay verbatim JSON"
    );
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, ch) in html[start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '[' | '{' => depth += 1,
            ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    let text = &html[start..start + offset + ch.len_utf8()];
                    return serde_json::from_str(text).unwrap_or_else(|e| {
                        panic!("embedded {var} literal is not valid JSON: {e}")
                    });
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced {var} literal in docs/architecture_visualizer.html");
}

/// Walks every string leaf in a JSON value, yielding `(path, text)`.
fn string_leaves(v: &Value, path: &str, out: &mut Vec<(String, String)>) {
    match v {
        Value::String(t) => out.push((path.to_string(), t.clone())),
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                string_leaves(item, &format!("{path}[{i}]"), out);
            }
        }
        Value::Object(map) => {
            for (k, item) in map {
                string_leaves(item, &format!("{path}.{k}"), out);
            }
        }
        _ => {}
    }
}

/// Every published section carries a provenance entry (AGENTS.md section 8.7).
#[test]
fn test_every_data_section_has_provenance() {
    let data = load_json();
    let prov = data
        .get("provenance")
        .and_then(Value::as_object)
        .expect("docs/visualizer_data.json must carry a top-level `provenance` map");

    for section in [
        "node_ladder",
        "benchmarks",
        "memory_budget",
        "stock_vs_expanse",
        "modern_architecture",
        "embedded_32bit_benchmarks",
        "depth_census",
    ] {
        assert!(
            data.get(section).is_some(),
            "docs/visualizer_data.json must contain section {section}"
        );
        assert!(
            prov.contains_key(section),
            "section {section} has no `provenance` entry -- every published number \
             needs a source (AGENTS.md section 8.7)"
        );
    }
    // Sub-sections whose numbers come from different runs must say so separately.
    for key in [
        "ycsb_benchmarks.workloads.throughput_mops",
        "ycsb_benchmarks.workloads.latency_and_memory",
        "ycsb_benchmarks.concurrency_scaling",
        "large_value_benchmarks.inlining_speedups",
        "large_value_benchmarks.predicate_scan_selectivity",
    ] {
        assert!(prov.contains_key(key), "missing provenance entry for {key}");
    }
}

/// No stamped narrative performance claims outside `provenance`
/// (AGENTS.md section 8.2). This is what let "45% faster than Stock Judy"
/// and "SIMD demotion saves -77% instrs" sit in a published artifact.
#[test]
fn test_no_stamped_narrative_claims() {
    let mut data = load_json();
    // `provenance` is the one place an honest retraction narrative belongs.
    data.as_object_mut()
        .expect("top level object")
        .remove("provenance");

    let banned = [
        "faster",
        "slower",
        "speedup",
        "outperform",
        "beats",
        "saves",
        "saving",
        "% reduction",
        "reduces",
        "advantage",
        "win rationale",
        "better than",
        "than stock",
        "vs stock",
    ];
    let mut leaves = Vec::new();
    string_leaves(&data, "", &mut leaves);
    for (path, text) in leaves {
        let lower = text.to_lowercase();
        for word in banned {
            assert!(
                !lower.contains(word),
                "narrative performance claim {word:?} in {path}: {text:?}\n\
                 AGENTS.md section 8.2 forbids stamped narrative constants in \
                 published artifacts. Put the derivation in `provenance`, or drop \
                 the string."
            );
        }
    }
}

/// The density sweep published for `docs/ARCHITECTURE.md` §3.5 is recomputed
/// from the engine: the whole 64-bit column, and the three cross-width pairs
/// that make the "one curve in λ" claim (63-bit at N equals 64-bit at 2N,
/// 62-bit at N equals 64-bit at 4N). Deterministic byte accounting, so the
/// comparison is exact to the published two decimals, and a node-ladder
/// change that moves the curve fails here before the chart republishes it.
///
/// Pins the default layout's published figures; the diagnostic
/// `ablation-leaf-class-10` ladder moves them by design (#1257), so that arm
/// compiles the pin out.
#[test]
#[cfg(not(feature = "ablation-leaf-class-10"))]
fn test_density_sweep_matches_engine() {
    let assets: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(
            repo_root()
                .join("docs")
                .join("assets")
                .join("data")
                .join("bench_assets.json"),
        )
        .expect("read bench_assets.json"),
    )
    .expect("parse bench_assets.json");
    let block = &assets["density_sweep"];
    assert_eq!(
        block["meta"]["leaf_cap"].as_u64(),
        Some(LEAF_CAP as u64),
        "density_sweep.meta.leaf_cap must be the compiled LEAF_CAP"
    );
    let cells = block["cells"].as_array().expect("density_sweep.cells");
    let cell = |n: u64, bits: u64| -> &serde_json::Value {
        cells
            .iter()
            .find(|c| c["n"].as_u64() == Some(n) && c["bits"].as_u64() == Some(bits))
            .unwrap_or_else(|| panic!("density_sweep lacks the cell n={n} bits={bits}"))
    };

    fn sweep_cell(n: usize, bits: u32) -> (f64, f64) {
        let mask = if bits == 64 {
            u64::MAX
        } else {
            (1u64 << bits) - 1
        };
        let mut rng = 0x0DDB_1A5E_5EED_0001u64;
        let mut set = ExpanseSet::new();
        let mut map = ExpanseMap::new();
        for _ in 0..n {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            let k = rng & mask;
            set.insert(k);
            map.insert(k, !k);
        }
        (
            set.mem_used() as f64 / set.len().max(1) as f64,
            map.mem_used() as f64 / map.len().max(1) as f64,
        )
    }

    // The 64-bit column, every population.
    for c in cells.iter().filter(|c| c["bits"].as_u64() == Some(64)) {
        let n = c["n"].as_u64().unwrap() as usize;
        let (set_bpk, map_bpk) = sweep_cell(n, 64);
        let lambda = n as f64 / 65_536.0;
        assert!(
            (f(c, "lambda") - round_to(lambda, 4)).abs() < 1e-9,
            "n={n}: published λ {} but N / 2^16 = {lambda:.4}",
            f(c, "lambda")
        );
        assert!(
            (f(c, "set_bpk") - round_to(set_bpk, 2)).abs() < 1e-9,
            "n={n} @64: published {} B/key (set) but the engine measures {set_bpk:.2}. \
             Re-run `cargo run --release -p expanse-trie --example keyspace_density -- --json` \
             and merge the block into docs/assets/data/bench_assets.json.",
            f(c, "set_bpk")
        );
        assert!(
            (f(c, "map_bpk") - round_to(map_bpk, 2)).abs() < 1e-9,
            "n={n} @64: published {} B/key (map) but the engine measures {map_bpk:.2}",
            f(c, "map_bpk")
        );
    }
    // Three cross-width pairs: the same λ reached by a narrower keyspace at a
    // smaller population. Published cells must agree with the engine, and the
    // two members of a pair must agree with each other within the rounding of
    // two decimals plus the small PRNG-collision difference between a masked
    // and an unmasked stream (the METHODOLOGY §9.4 sweep saw ≤ 0.05 B/key).
    for (n_narrow, bits, n_wide) in [
        (100_000usize, 63u32, 200_000usize),
        (200_000, 63, 400_000),
        (100_000, 62, 400_000),
    ] {
        let (narrow_set, _) = sweep_cell(n_narrow, bits);
        let published = f(cell(n_narrow as u64, bits as u64), "set_bpk");
        assert!(
            (published - round_to(narrow_set, 2)).abs() < 1e-9,
            "n={n_narrow} @{bits}: published {published} B/key but the engine measures {narrow_set:.2}"
        );
        let wide = f(cell(n_wide as u64, 64), "set_bpk");
        assert!(
            (published - wide).abs() <= 0.05,
            "{bits}-bit at N={n_narrow} ({published}) must land on 64-bit at N={n_wide} ({wide}): one curve in λ"
        );
    }
    // The second tooth: one byte level down (58..55 bits, plus the 56-bit
    // ladder). Recomputed in full — these are the cells that say the cascade
    // repeats at λ ≈ 256 × LEAF_CAP, and nothing else in the suite covers it.
    for (n, bits) in [
        (2_000_000usize, 58u32),
        (2_000_000, 57),
        (1_200_000, 56),
        (1_700_000, 56),
        (2_000_000, 56),
        (2_700_000, 56),
        (2_000_000, 55),
    ] {
        let (set_bpk, map_bpk) = sweep_cell(n, bits);
        let c = cell(n as u64, bits as u64);
        let lambda = n as f64 / (1u64 << (bits - 48)) as f64;
        assert!(
            (f(c, "lambda") - round_to(lambda, 4)).abs() < 1e-9,
            "{n} @{bits}: published λ {} but N / 2^(bits-48) = {lambda:.4}",
            f(c, "lambda")
        );
        assert!(
            (f(c, "set_bpk") - round_to(set_bpk, 2)).abs() < 1e-9,
            "{n} @{bits}: published {} B/key (set) but the engine measures {set_bpk:.2}",
            f(c, "set_bpk")
        );
        assert!(
            (f(c, "map_bpk") - round_to(map_bpk, 2)).abs() < 1e-9,
            "{n} @{bits}: published {} B/key (map) but the engine measures {map_bpk:.2}",
            f(c, "map_bpk")
        );
    }
    // The census is a decomposition, not a second measurement: at every
    // census cell the per-form byte attribution must sum to the cell's
    // `mem_used`, and the cascade count must be the level-6 branch count.
    for c in block["census"].as_array().expect("density_sweep.census") {
        let nb = &c["node_bytes"];
        let sum: u64 = [
            "immed_values",
            "leaf_linear",
            "leaf_bitmap",
            "branch_l3",
            "branch_l7",
            "branch_b",
            "branch_u",
        ]
        .iter()
        .map(|k| {
            nb[k]
                .as_u64()
                .unwrap_or_else(|| panic!("census node_bytes.{k}"))
        })
        .sum();
        assert_eq!(
            sum,
            nb["total"].as_u64().unwrap(),
            "census node_bytes total is not the sum of its forms"
        );
        assert_eq!(
            sum,
            c["mem_used"].as_u64().unwrap(),
            "census node_bytes must equal mem_used"
        );
        let n = c["n"].as_u64().unwrap() as f64;
        assert!(
            (f(c, "bytes_per_key") - round_to(sum as f64 / n, 4)).abs() < 1e-9,
            "census bytes_per_key must be mem_used / N"
        );
    }
}

/// Retracted figures must never reappear in the published artifacts (JSON, HTML, Assets).
#[test]
fn test_retracted_figures_absent() {
    let mut data = load_json();
    if let Some(obj) = data.as_object_mut() {
        obj.remove("provenance");
        obj.remove("removed_for_lack_of_provenance");
    }
    let json_text = serde_json::to_string(&data).expect("serialize");

    let html_path = repo_root()
        .join("docs")
        .join("architecture_visualizer.html");
    let html_text = if html_path.exists() {
        fs::read_to_string(&html_path).expect("read architecture_visualizer.html")
    } else {
        String::new()
    };

    let assets_path = repo_root()
        .join("docs")
        .join("assets")
        .join("data")
        .join("bench_assets.json");
    let assets_text = if assets_path.exists() {
        let mut a_data: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&assets_path).unwrap()).unwrap();
        if let Some(obj) = a_data.as_object_mut() {
            obj.remove("provenance");
            obj.remove("retraction");
        }
        serde_json::to_string(&a_data).unwrap()
    } else {
        String::new()
    };

    // 1. The retracted 95/5 write-mixed `SyncExpanseMap` curve (unbounded u64 keys)
    for figure in ["19.63", "27.94", "35.62", "33.97", "28.84"] {
        assert!(
            !json_text.contains(figure) && !assets_text.contains(figure),
            "retracted concurrency figure {figure} is published again -- the curve \
             probed unbounded u64 keys (#375); the bounded-keyspace measurement is \
             docs/benchmarks/concurrency/README.md section 12"
        );
    }
    // 2. The retracted vs-libjudy wall-clock random-lookup reading (unmeasured ns).
    // A latency in ns, so it is looked for outside the concurrency chart blocks,
    // whose values are M ops/s: the #1280 re-measurement's `SyncExpanseMap` 50/50
    // cell at 4 threads is 48.6 M ops/s, a different quantity with the same digits.
    let assets_ns_text = if assets_path.exists() {
        let mut a_data: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&assets_path).unwrap()).unwrap();
        if let Some(obj) = a_data.as_object_mut() {
            obj.remove("provenance");
            obj.remove("retraction");
            obj.remove("concurrency");
            obj.remove("sync32_health");
        }
        serde_json::to_string(&a_data).unwrap()
    } else {
        String::new()
    };
    for figure in ["26.8", "48.6"] {
        assert!(
            !json_text.contains(figure) && !assets_ns_text.contains(figure),
            "retracted vs-libjudy wall-clock figure {figure} ns is published again -- \
             see README.md and docs/BENCHMARKING.md"
        );
    }
    // 3. The retracted YCSB Workload E ExpanseMap throughput (#375)
    assert!(
        !json_text.contains("15.26") && !assets_text.contains("15.26"),
        "retracted YCSB Workload E figure 15.26 Mops/s is published again (#375)"
    );

    // 4. Refuted DRAM-latency-bound mechanism claim absent from visualizer HTML unless marked refuted/retracted
    for line in html_text.lines() {
        if line.contains("DRAM-latency-bound") {
            let lower = line.to_lowercase();
            assert!(
                lower.contains("refuted")
                    || lower.contains("retracted")
                    || lower.contains("unmeasured"),
                "unretracted DRAM-latency-bound mechanism claim in visualizer HTML: {line}"
            );
        }
    }
}

/// Every benchmark row must name an arm that exists in the harness.
/// `set_insert / small` was published although `set_insert` carries no
/// `#[bench::small]` arm.
#[test]
fn test_benchmark_rows_match_harness_arms() {
    let benches = fs::read_to_string(
        repo_root()
            .join("crates")
            .join("expanse")
            .join("benches")
            .join("instructions.rs"),
    )
    .expect("failed to read benches/instructions.rs");

    // Collect `#[bench::<dist>]` attributes and attach them to the `fn` they
    // decorate.
    let mut harness: std::collections::BTreeSet<String> = Default::default();
    let mut pending: Vec<String> = Vec::new();
    for line in benches.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("#[bench::") {
            pending.push(
                rest.chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect(),
            );
        } else if let Some(rest) = line.strip_prefix("fn ") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            for dist in pending.drain(..) {
                harness.insert(format!("{name}/{dist}"));
            }
        }
    }
    assert!(
        harness.contains("map_insert/random"),
        "harness arm parse failed -- expected map_insert/random in {harness:?}"
    );

    let data = load_json();
    for row in data["benchmarks"].as_array().expect("benchmarks array") {
        let id = s(row, "id");
        assert!(
            harness.contains(id),
            "docs/visualizer_data.json publishes benchmark arm {id:?}, which does not \
             exist in crates/expanse/benches/instructions.rs. Known arms: {harness:?}"
        );
        assert_eq!(
            s(row, "name"),
            id.replace('/', " / "),
            "benchmark `name` must be the `id` with spaces around the slash"
        );
    }
}

/// The benchmark table's derived columns must actually be derived.
#[test]
fn test_benchmark_derived_columns() {
    let data = load_json();
    for row in data["benchmarks"].as_array().expect("benchmarks array") {
        let id = s(row, "id");
        let v1 = f(row, "instructions_v1");
        let v3 = f(row, "instructions_v3");

        let expected_per_op = round_to(v1 / BENCH_POP, 2);
        assert!(
            (f(row, "instr_per_op_v1") - expected_per_op).abs() < 1e-9,
            "{id}: instr_per_op_v1 must be instructions_v1 / {BENCH_POP} = \
             {expected_per_op}, got {}",
            f(row, "instr_per_op_v1")
        );

        assert_eq!(
            s(row, "v3_delta"),
            format!("{:.2}%", (v3 - v1) / v1 * 100.0),
            "{id}: v3_delta must be derived from the two instruction counts"
        );
    }
}

/// The vs-libjudy table's ratio columns must follow from the raw counts, and
/// the columns withdrawn for lack of provenance must stay withdrawn.
#[test]
fn test_stock_vs_expanse_derived_columns() {
    let data = load_json();
    let rows = data["stock_vs_expanse"].as_array().expect("stock array");
    assert!(!rows.is_empty());
    for row in rows {
        let op = s(row, "op");
        let v1 = f(row, "expanse_so_v1");
        let v3 = f(row, "expanse_so_v3");
        let stock = f(row, "stock_libjudy");
        let ratio = v3 / stock;

        assert_eq!(
            s(row, "ratio_so"),
            format!("{ratio:.2}x"),
            "{op}: ratio_so must be expanse_so_v3 / stock_libjudy"
        );
        assert_eq!(
            s(row, "hw_delta"),
            format!("{:.2}%", (v3 - v1) / v1 * 100.0),
            "{op}: hw_delta must be the v1 -> v3 instruction delta"
        );
        assert_eq!(
            row["is_win"].as_bool().expect("is_win"),
            ratio < 1.0,
            "{op}: is_win must follow from ratio_so, not be asserted by hand"
        );
        // Columns with no committed count and no stated model stay removed.
        for gone in ["ratio_rlib", "est_cycles_so", "notes"] {
            assert!(
                row.get(gone).is_none(),
                "{op}: `{gone}` was removed for lack of provenance (#384); re-add it \
                 only together with the artifact it derives from"
            );
        }
    }
}

/// Every memory cell is recomputed from the engine. This is the gate that
/// would have caught the "Random Uniform 1M = 16.31 B/key" row -- 16.31 is
/// the *sparse* `i << 40` figure, not the random-uniform one.
///
/// Pins the default layout's published figures; the diagnostic
/// `ablation-leaf-class-10` ladder moves them by design (#1257), so that arm
/// compiles the pin out.
#[test]
#[cfg(not(feature = "ablation-leaf-class-10"))]
fn test_memory_budget_matches_engine() {
    let data = load_json();
    let rows = data["memory_budget"]
        .as_array()
        .expect("memory_budget array");

    // The label a reader sees must map to the generator that produced the row.
    let dists = [
        ("Sequential (0..N)", "sequential"),
        ("Random Uniform (64-bit)", "random"),
        ("Clustered (256-key runs)", "clustered"),
        ("Clustered-wide (4096-key runs)", "clustered-wide"),
        ("Sparse (i << 40)", "sparse"),
    ];
    assert_eq!(
        rows.len(),
        dists.len(),
        "memory_budget must publish exactly the distributions \
         crates/expanse/examples/bytes_per_key.rs measures"
    );

    for (row, (label, dist)) in rows.iter().zip(dists) {
        assert_eq!(s(row, "dist"), label, "unexpected memory_budget row label");
        for (pop, set_key, map_key) in [
            (1_000usize, "set_1k", "map_1k"),
            (100_000, "set_100k", "map_100k"),
            (1_000_000, "set_1m", "map_1m"),
        ] {
            let (set_bpk, map_bpk) = bytes_per_key(dist, pop);
            assert!(
                (f(row, set_key) - round_to(set_bpk, 2)).abs() < 1e-9,
                "{label} {set_key}: published {} B/key but the engine measures \
                 {set_bpk:.2} B/key (mem_used()/len, deterministic). Re-run \
                 `cargo run --release -p expanse-trie --example bytes_per_key`.",
                f(row, set_key)
            );
            assert!(
                (f(row, map_key) - round_to(map_bpk, 2)).abs() < 1e-9,
                "{label} {map_key}: published {} B/key but the engine measures \
                 {map_bpk:.2} B/key",
                f(row, map_key)
            );
        }
        // The published ceilings are the committed regression budget.
        assert!(
            f(row, "set_1m") <= f(row, "set_ceiling_1m"),
            "{label}: set_1m exceeds its published ceiling"
        );
        assert!(
            f(row, "map_1m") <= f(row, "map_ceiling_1m"),
            "{label}: map_1m exceeds its published ceiling"
        );
    }
}

/// The 32-bit density rows are recomputed too. The published figures
/// (0.51 / 0.63 / 8.03 / 8.00 B/key) matched none of the real ones -- the
/// CAN row was off by roughly 20x.
#[test]
fn test_embedded_32bit_matches_engine() {
    let data = load_json();
    let rows = data["embedded_32bit_benchmarks"]["workloads"]
        .as_array()
        .expect("embedded_32bit_benchmarks.workloads array");

    let mut measured: std::collections::BTreeMap<&str, (usize, usize)> = Default::default();

    let n_sensor = 10_000usize;
    let mut sensor = ExpanseSet32::new();
    for i in 0..n_sensor {
        sensor.insert(1_700_000_000 + i as Key32);
    }
    #[cfg(feature = "ablation-no-full-expanse32")]
    {
        assert_eq!(sensor.mem_used(), 3_152);
        measured.insert("Clustered Sensor Timestamps", (n_sensor, 656));
    }
    #[cfg(not(feature = "ablation-no-full-expanse32"))]
    measured.insert("Clustered Sensor Timestamps", (n_sensor, sensor.mem_used()));

    let n_can = 500usize;
    let mut can = ExpanseSet32::new();
    for i in 0..n_can as Key32 {
        can.insert((i * 100_007) & 0x1FFF_FFFF);
    }
    measured.insert("Sparse CAN-Bus 29-bit Identifiers", (n_can, can.mem_used()));

    let n_routes = 2_000usize;
    let mut routes = ExpanseMap32::new();
    for i in 0..n_routes as Key32 {
        let ip = (10 << 24) | ((i / 256) << 16) | ((i % 256) << 8);
        routes.insert(ip, i % 16);
    }
    measured.insert(
        "IPv4 Subnet /24 Routing Table",
        (n_routes, routes.mem_used()),
    );

    assert_eq!(
        rows.len(),
        measured.len(),
        "embedded_32bit_benchmarks must publish exactly the workloads \
         crates/expanse/examples/bytes_per_key_32.rs reports a B/key for"
    );

    for row in rows {
        let workload = s(row, "workload");
        let (n, mem) = *measured
            .get(workload)
            .unwrap_or_else(|| panic!("unknown 32-bit workload {workload:?}"));
        assert_eq!(
            row["keys"].as_u64().expect("keys") as usize,
            n,
            "{workload}: population mismatch"
        );
        assert_eq!(
            row["mem_used_bytes"].as_u64().expect("mem_used_bytes") as usize,
            mem,
            "{workload}: published mem_used() disagrees with the engine"
        );
        let expected = round_to(mem as f64 / n as f64, 4);
        assert!(
            (f(row, "bytes_per_key") - expected).abs() < 1e-9,
            "{workload}: published {} B/key, engine measures {expected} B/key",
            f(row, "bytes_per_key")
        );
        // A comparative baseline that resolves to no measurement stays out.
        for gone in ["btreeset_bpk", "btreemap_bpk", "memory_saving", "notes"] {
            assert!(
                row.get(gone).is_none(),
                "{workload}: `{gone}` was removed for lack of a measured baseline (#384)"
            );
        }
    }
}

/// YCSB derived columns, plus: the concurrency section must be labelled for
/// what it actually measures.
#[test]
fn test_ycsb_derived_and_concurrency_labelled() {
    let data = load_json();
    let ycsb = &data["ycsb_benchmarks"];

    for w in ycsb["workloads"].as_array().expect("ycsb workloads") {
        let name = s(w, "workload");
        for engine in ["expanse_blobmap", "btreemap", "skipmap", "expanse_map_u64"] {
            let e = &w[engine];
            let expected = round_to(f(e, "mem_mb") * 1_048_576.0 / 100_000.0, 1);
            assert!(
                (f(e, "bytes_per_key") - expected).abs() < 1e-9,
                "{name}/{engine}: bytes_per_key must be mem_mb * 1 MiB / 100,000 keys \
                 = {expected}, got {}",
                f(e, "bytes_per_key")
            );
        }
        let blob = f(&w["expanse_blobmap"], "throughput_mops");
        assert_eq!(
            s(w, "speedup_vs_btree"),
            format!("{:.2}x", blob / f(&w["btreemap"], "throughput_mops")),
            "{name}: speedup_vs_btree must be derived from the two throughputs"
        );
        assert_eq!(
            s(w, "speedup_vs_skip"),
            format!("{:.2}x", blob / f(&w["skipmap"], "throughput_mops")),
            "{name}: speedup_vs_skip must be derived from the two throughputs"
        );
    }

    let conc = &ycsb["concurrency_scaling"];
    assert_eq!(
        s(conc, "harness"),
        "crates/expanse/benches/concurrency.rs",
        "concurrency_scaling must name its harness"
    );
    let workloads = conc["workloads"].as_array().expect("concurrency workloads");
    let mixed = workloads
        .iter()
        .find(|w| s(w, "workload").contains("50%"))
        .expect("concurrency_scaling must publish the 50/50 write-mixed rows");
    // benches/concurrency.rs picks a read or a write per operation inside one
    // thread loop, so the 50/50 read-op column is a mixed-workload rate.
    // Publishing it as "read scaling" is exactly the mislabel this section had
    // to correct.
    let note = s(mixed, "metric_note").to_lowercase();
    assert!(
        note.contains("mixed") && note.contains("not read scaling"),
        "the 50/50 rows must be labelled a mixed-workload read-op rate, NOT read \
         scaling -- each bench thread picks a read or a write per operation in one \
         loop, so a thread waiting on a write is not reading. Got: {note:?}"
    );
    // What made the retracted curve wrong was its keyspace: it probed unbounded
    // u64 keys and so timed a near-100%-miss walk (#375). Its figures are pinned
    // above; this pins the property. The curve's direction is not pinned,
    // because it is a measurement: on the engine measured in
    // docs/benchmarks/concurrency/README.md section 12 it rises.
    assert!(
        s(conc, "keyspace").contains("bounded"),
        "concurrency_scaling must come from the bounded keyspace (#375), got {:?}",
        s(conc, "keyspace")
    );
    // docs/BENCHMARKING.md publishes the per-thread rows rounded to 0.1 Mops/s
    // and the scaling factor from the full-precision run, so the two agree only
    // to within the rounding envelope -- but they must still agree.
    for w in workloads {
        let name = s(w, "workload");
        let r = w["rows"].as_array().expect("rows");
        let lo = f(&r[0], "read_mops");
        let hi = f(&r[r.len() - 1], "read_mops");
        let published: f64 = s(w, "scale_at_16t")
            .trim_end_matches('x')
            .parse()
            .expect("scale_at_16t must parse");
        let derived = hi / lo;
        assert!(
            (published - derived).abs() <= (derived * 0.05).max(0.02),
            "{name}: scale_at_16t {published} does not follow from the published rows \
             ({hi} / {lo} = {derived:.3})"
        );
    }
}

/// `modern_architecture` must match the compiled layout, not a stale draft.
#[test]
fn test_modern_architecture_matches_source() {
    let data = load_json();
    let ma = &data["modern_architecture"];

    assert_eq!(
        ma["value_slot"]["word_size_bytes"].as_u64(),
        Some(core::mem::size_of::<u64>() as u64)
    );
    // Tags as declared by `SlotTag` in crates/expanse/src/slot.rs. `ArenaShort`
    // (0x10) / `ArenaLong` (0x11) were replaced by the single `ArenaMeta`
    // encoding and must not reappear in the published artifact.
    let tags: Vec<&str> = ma["value_slot"]["modes"]
        .as_array()
        .expect("value_slot.modes")
        .iter()
        .map(|m| s(m, "tag"))
        .collect();
    assert_eq!(
        tags,
        vec![
            "0x00..=0x07",
            "0x10",
            "0x12",
            "0x20",
            "0x22..=0x23",
            "0x28..=0x2E",
            "0xFF"
        ],
        "value_slot tags must match SlotTag in crates/expanse/src/slot.rs"
    );
    // Each published tag range decodes to the family its mode names, and
    // every byte that decodes to something other than RawWord is published.
    {
        use expanse_trie::slot::SlotTag;
        let parse = |t: &str| {
            u8::from_str_radix(t.trim().trim_start_matches("0x"), 16)
                .unwrap_or_else(|e| panic!("bad tag {t:?}: {e}"))
        };
        let mut covered = [false; 256];
        for m in ma["value_slot"]["modes"]
            .as_array()
            .expect("value_slot.modes")
        {
            let (tag, mode) = (s(m, "tag"), s(m, "mode"));
            let (lo, hi) = match tag.split_once("..=") {
                Some((a, b)) => (parse(a), parse(b)),
                None => (parse(tag), parse(tag)),
            };
            for b in lo..=hi {
                covered[b as usize] = true;
                let decoded = SlotTag::from_u8(b);
                let family_ok = match mode {
                    "Inline Payload" => decoded.is_raw_inline(),
                    "ArenaMeta" => decoded == SlotTag::ArenaMeta,
                    "External" => decoded == SlotTag::External,
                    "Raw Word" => decoded == SlotTag::RawWord,
                    m if m.starts_with("Compressed") => {
                        decoded.is_compressed_inline()
                            && format!("{decoded:?}").starts_with(
                                m.split("..")
                                    .next()
                                    .unwrap()
                                    .trim_end_matches(char::is_numeric),
                            )
                    }
                    other => panic!("unknown value_slot mode {other:?}"),
                };
                assert!(
                    family_ok,
                    "value_slot mode {mode:?} publishes tag {b:#04x}, which SlotTag::from_u8 \
                     decodes as {decoded:?}"
                );
            }
        }
        for b in 0..=255u8 {
            if SlotTag::from_u8(b) != SlotTag::RawWord {
                assert!(
                    covered[b as usize],
                    "SlotTag::from_u8({b:#04x}) = {:?} is missing from value_slot.modes",
                    SlotTag::from_u8(b)
                );
            }
        }
    }
    // Reserved tags are published as reserved, not as working encodings.
    for m in ma["value_slot"]["modes"]
        .as_array()
        .expect("value_slot.modes")
    {
        if s(m, "mode") == "External" {
            assert!(
                s(m, "alloc").contains("reserved and unused"),
                "{} is reserved and unused (slot.rs); got {:?}",
                s(m, "mode"),
                s(m, "alloc")
            );
        }
    }
    let modes: Vec<&str> = ma["value_slot"]["modes"]
        .as_array()
        .expect("value_slot.modes")
        .iter()
        .map(|m| s(m, "mode"))
        .collect();
    assert!(
        modes.contains(&"ArenaMeta") && !modes.iter().any(|m| m.contains("Arena Short")),
        "the sole arena encoding is `ArenaMeta` (tag 0x10); got {modes:?}"
    );

    assert_eq!(
        ma["edge_32"]["edge_size_bytes"].as_u64(),
        Some(core::mem::size_of::<Edge32>() as u64),
        "edge_32.edge_size_bytes must equal size_of::<Edge32>()"
    );
    assert_eq!(
        s(&ma["edge_32"], "edge_size_vs_64bit"),
        format!(
            "{} B (Edge32) vs {} B (Edge on 64-bit targets)",
            core::mem::size_of::<Edge32>(),
            core::mem::size_of::<Edge>()
        ),
        "the 32-bit edge comparison must be derived from the two compiled sizes"
    );
}

/// Large-value rows: derived ratios, and no back-solved absolutes.
#[test]
fn test_large_value_rows_derived() {
    let data = load_json();
    let lv = &data["large_value_benchmarks"];

    for row in lv["inlining_speedups"]
        .as_array()
        .expect("inlining_speedups")
    {
        let size = s(row, "size");
        // A cell with no committed measurement is null, never interpolated.
        let get_ours = row["expanse_get_ns"].as_f64();
        let get_theirs = row["btree_get_ns"].as_f64();
        match (get_ours, get_theirs) {
            (Some(a), Some(b)) => assert_eq!(
                s(row, "get_speedup"),
                format!("{:.2}x", b / a),
                "{size}: get_speedup must be derived from the two times"
            ),
            (None, None) => assert!(
                row.get("source").is_some(),
                "{size}: a row without absolute times must cite where its ratios come from"
            ),
            _ => panic!("{size}: one of the two get times is missing -- publish both or neither"),
        }
        assert!(
            row.get("expanse_ins_ns").is_some(),
            "{size}: insert columns must be present (null when unmeasured)"
        );
    }

    for row in lv["predicate_scan_selectivity"]
        .as_array()
        .expect("predicate_scan_selectivity")
    {
        let sel = s(row, "selectivity");
        let ratio = f(row, "naive_deref_ms") / f(row, "columnar_scan_ms");
        let published: f64 = s(row, "speedup")
            .trim_end_matches('x')
            .parse()
            .expect("speedup must parse");
        assert!(
            (published - ratio).abs() <= 0.011,
            "{sel}: speedup {published} does not follow from {} / {}",
            f(row, "naive_deref_ms"),
            f(row, "columnar_scan_ms")
        );
    }

    // Withdrawn by #384 for lack of a tagged host and a committed artifact;
    // republished from run 33359817925 once both existed (#382 item 7). The
    // assertion inverts with the condition: what was "must be absent" is now
    // "may be present only while the artifact backing it is committed and every
    // published bound follows from it".
    let gc = lv
        .get("arena_gc_compaction")
        .expect("arena_gc_compaction must be published once its artifact is committed");

    let artifact = s(gc, "artifact");
    assert!(
        repo_root().join(artifact).is_file(),
        "arena_gc_compaction cites {artifact}, which is not committed -- a pause \
         time must resolve to an artifact of the run that produced it (AGENTS.md 8.7)"
    );
    assert!(
        s(gc, "source").contains("run "),
        "arena_gc_compaction must name the run it was measured on"
    );

    for row in gc["rows"].as_array().expect("arena_gc_compaction rows") {
        let label = format!("{} @ {}", s(row, "churn"), row["entries"]);
        let (point, lo, hi) = (
            f(row, "pause_us"),
            f(row, "ci_lower_us"),
            f(row, "ci_upper_us"),
        );
        assert!(lo < hi, "{label}: interval [{lo}, {hi}] is not ordered");
        assert!(
            lo <= point && point <= hi,
            "{label}: point estimate {point} lies outside its own interval [{lo}, {hi}] -- \
             point and interval must share one definition (AGENTS.md 8.4)"
        );
        // The published relative width must follow from the bounds it summarises,
        // so a hand-edited cell cannot claim a tighter interval than it has.
        let derived = (hi - lo) / point * 100.0;
        let published = f(row, "ci_rel_width_pct");
        assert!(
            (derived - published).abs() <= 0.1,
            "{label}: ci_rel_width_pct {published} does not follow from ({hi} - {lo}) / {point}"
        );
        // A wide interval must say so rather than reading like the tight ones.
        if published > 10.0 {
            assert!(
                row.get("note").is_some(),
                "{label}: interval is {published:.1}% wide and carries no note"
            );
        }
    }
}

/// The HTML's embedded standalone-mode copy must equal the JSON. Two
/// hand-maintained copies of the same table is how the memory rows, the
/// concurrency curve and the benchmark field names drifted apart.
#[test]
fn test_html_embedded_datasets_match_json() {
    let data = load_json();
    let html = load_html();

    for (var, key) in [
        ("BENCHMARK_DATA", "benchmarks"),
        ("STOCK_VS_EXPANSE_DATA", "stock_vs_expanse"),
        ("MEMORY_DATA", "memory_budget"),
        ("YCSB_BENCHMARKS_DATA", "ycsb_benchmarks"),
        ("LARGE_VALUE_BENCHMARKS_DATA", "large_value_benchmarks"),
        (
            "EMBEDDED_32BIT_BENCHMARKS_DATA",
            "embedded_32bit_benchmarks",
        ),
        ("DEPTH_CENSUS", "depth_census"),
    ] {
        let embedded = extract_embedded_literal(&html, var);
        assert_eq!(
            &embedded, &data[key],
            "docs/architecture_visualizer.html `{var}` (the file:/// fallback copy) \
             has drifted from docs/visualizer_data.json `{key}`. The JSON is the \
             source of truth; regenerate the embedded literal from it."
        );
    }
}

/// The live-data loader must be able to render everything it loads.
#[test]
fn test_live_loader_covers_every_dataset() {
    let html = load_html();
    for var in [
        "BENCHMARK_DATA",
        "STOCK_VS_EXPANSE_DATA",
        "MEMORY_DATA",
        "YCSB_BENCHMARKS_DATA",
        "LARGE_VALUE_BENCHMARKS_DATA",
        "EMBEDDED_32BIT_BENCHMARKS_DATA",
        "DEPTH_CENSUS",
    ] {
        // `const` would make checkLiveDataSource()'s reassignment throw.
        assert!(
            html.contains(&format!("let {var} = ")),
            "{var} must be declared with `let`: checkLiveDataSource() reassigns it \
             when the page is served over http(s)"
        );
    }
    for key in [
        "liveData.benchmarks",
        "liveData.stock_vs_expanse",
        "liveData.memory_budget",
        "liveData.ycsb_benchmarks",
        "liveData.large_value_benchmarks",
        "liveData.embedded_32bit_benchmarks",
        "liveData.depth_census",
    ] {
        assert!(
            html.contains(key),
            "checkLiveDataSource() must refresh {key} from docs/visualizer_data.json"
        );
    }
}

/// Markdown counterpart to [`test_no_stamped_narrative_claims`].
///
/// The JSON scanner bans narrative words outright, which works because
/// `visualizer_data.json` is data -- prose has no business in it. Markdown
/// cannot use that rule: `docs/BENCHMARKING.md` legitimately says "faster"
/// on most pages, and the corrections record legitimately *names* a
/// retracted figure in order to retract it.
///
/// So this gate matches a retracted figure only when it appears in its
/// original claim context, and only when no retraction marker sits within
/// three lines. That combination is what distinguishes republishing a
/// withdrawn number from documenting that it was withdrawn.
///
/// Calibrated against the tree at the commit that added it: a bare-figure
/// scan flagged 8 lines, 7 of them false positives (`32.3 ns` is stock
/// libjudy's real measured figure; `-3.08%` is an unrelated delta). This
/// form flagged exactly one -- `docs/DATABASE.md` republishing the
/// retracted Workload E row -- which is fixed in the same commit.
#[test]
fn test_retracted_figures_absent_from_markdown() {
    let reg_path = repo_root().join(".github").join("superseded-figures.json");
    let reg_val: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(&reg_path).expect("read .github/superseded-figures.json"),
    )
    .expect("parse superseded-figures.json");

    let figures = reg_val
        .get("figures")
        .and_then(|f| f.as_array())
        .expect("figures array");

    const MARKERS: &[&str] = &[
        "retract",
        "withdraw",
        "supersed",
        "correct",
        "previously",
        "no longer",
        "refuted",
        "stale",
        "anti-example",
        "strawman",
        "earlier",
        "was measured with",
        "both were",
        "unmeasured",
        "unverified",
    ];

    // Canonical claim literals and context terms for fast substring checks
    const CLAIMS: &[(&str, &[&str])] = &[
        ("15.26", &["workload e", "range scan", "scan"]),
        ("265.8", &["m ops", "mops", "thread", "scal"]),
        ("284.9", &["m ops", "mops", "set"]),
        ("12.0\u{d7}", &["thread", "scal"]),
        ("12.0x", &["thread", "scal"]),
        ("4.33", &["workload e", "scan", "expanse"]),
        ("4.33\u{d7}", &["workload e", "scan", "expanse"]),
        ("146.7", &["b/entry", "skiplist", "tower"]),
        ("45% faster", &["judy"]),
        ("11.1\u{d7}", &["densit", "rocksdb", "b/entry"]),
        (
            "1.11\u{d7}",
            &["random", "lookup", "stock", "judy", "deficit", "slower"],
        ),
        (
            "1.11x",
            &["random", "lookup", "stock", "judy", "deficit", "slower"],
        ),
        ("~11% slower", &["random", "lookup", "stock", "judy"]),
        ("11% slower", &["random", "lookup", "stock", "judy"]),
        (
            "DRAM-latency-bound",
            &["random", "lookup", "stock", "probe", "judy"],
        ),
    ];

    let mut offenders = Vec::new();
    for path in published_docs() {
        // Skip rulebook files that define the rules
        let p_str = path.to_string_lossy();
        if p_str.ends_with("AGENTS.md")
            || p_str.ends_with("CLAUDE.md")
            || p_str.ends_with("GEMINI.md")
        {
            continue;
        }

        let text = fs::read_to_string(&path).expect("read doc");
        let lines: Vec<&str> = text.lines().collect();
        for (idx, line) in lines.iter().enumerate() {
            let lower = line.to_lowercase();
            for (figure, contexts) in CLAIMS {
                if !line.contains(figure) {
                    continue;
                }
                let matches_context = if contexts.len() >= 2 {
                    contexts.iter().filter(|c| lower.contains(*c)).count() >= 2
                } else {
                    contexts.iter().any(|c| lower.contains(c))
                };
                if !matches_context {
                    continue;
                }
                // A retraction marker anywhere in the +/-3 line window means
                // the figure is being documented as withdrawn, not published.
                let lo = idx.saturating_sub(3);
                let hi = (idx + 4).min(lines.len());
                let window = lines[lo..hi].join("\n").to_lowercase();
                if MARKERS.iter().any(|m| window.contains(m)) {
                    continue;
                }
                offenders.push(format!(
                    "{}:{} republishes retracted figure {figure:?}: {}",
                    path.display(),
                    idx + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "retracted figures republished in docs without a retraction marker:\n{}\n\n\
         AGENTS.md section 8.7 forbids in-place backfilling. Either drop the figure or \
         state, within three lines, that it was withdrawn and what replaced it.",
        offenders.join("\n")
    );
    assert!(
        !figures.is_empty(),
        "superseded-figures.json must contain registered figures"
    );
}

/// Every tracked markdown doc + `docs/architecture_visualizer.html`.
fn published_docs() -> Vec<std::path::PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name == "target" || name == ".git" || name == "worktrees" {
                    continue;
                }
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "md") {
                out.push(path);
            }
        }
    }
    let root = repo_root();
    let mut out = vec![
        root.join("README.md"),
        root.join("AGENTS.md"),
        root.join("docs").join("architecture_visualizer.html"),
    ];
    for sub in &["docs", "crates", "bindings", "integrations", ".github"] {
        walk(&root.join(sub), &mut out);
    }
    let mut seen = std::collections::HashSet::new();
    let mut deduped = Vec::new();
    for p in out {
        if let Ok(canon) = p.canonicalize()
            && seen.insert(canon)
        {
            deduped.push(p);
        }
    }
    deduped.sort();
    deduped
}

/// `docs/BENCHMARKING.md` publishes the same bytes/key table as
/// `docs/visualizer_data.json`, in prose. [`test_memory_budget_matches_engine`]
/// gates the JSON copy; this gates the markdown one against the same engine
/// call, so the two artifacts cannot disagree.
///
/// They did. The `random (set)` row read `12.34 / 13.83 / 7.66` while the
/// engine measured `13.50 / 14.78 / 7.92` — same claimed method ("deterministic
/// allocation accounting via `NodeAlloc`, machine-independent"), different
/// numbers, and no shared source to reconcile them. Every other row happened to
/// agree, which is exactly why nobody noticed (#384).
///
/// Pins the default layout's published figures; the diagnostic
/// `ablation-leaf-class-10` ladder moves them by design (#1257), so that arm
/// compiles the pin out.
#[test]
#[cfg(not(feature = "ablation-leaf-class-10"))]
fn test_benchmarking_md_density_table_matches_engine() {
    // (markdown row label, `bytes_per_key.rs` distribution name)
    const ROWS: &[(&str, &str)] = &[
        ("sequential", "sequential"),
        ("clustered 256-run", "clustered"),
        ("clustered 4096-run", "clustered-wide"),
        ("random", "random"),
        ("sparse `i << 40`", "sparse"),
    ];
    let md = fs::read_to_string(repo_root().join("docs").join("BENCHMARKING.md"))
        .expect("read docs/BENCHMARKING.md");

    for (label, dist) in ROWS {
        let prefix = format!("| {label} |");
        let line = md
            .lines()
            .find(|l| l.starts_with(&prefix))
            .unwrap_or_else(|| {
                panic!("bytes/key table row {label:?} not found in BENCHMARKING.md")
            });

        // `| label | set 1k | set 100k | set 1M | map 1M | note |` -- cells
        // may carry ** emphasis.
        let cells: Vec<f64> = line
            .split('|')
            .skip(2)
            .take(4)
            .map(|c| {
                c.trim()
                    .trim_matches('*')
                    .parse::<f64>()
                    .unwrap_or_else(|_| panic!("row {label:?}: cell {c:?} is not a number"))
            })
            .collect();
        assert_eq!(
            cells.len(),
            4,
            "row {label:?} must publish set 1k/100k/1M and map 1M"
        );

        let columns = [
            (1_000usize, false),
            (100_000, false),
            (1_000_000, false),
            (1_000_000, true),
        ];
        for (cell, (pop, map)) in cells.iter().zip(columns) {
            let (set_bpk, map_bpk) = bytes_per_key(dist, pop);
            let expected = round_to(if map { map_bpk } else { set_bpk }, 2);
            assert!(
                (cell - expected).abs() < 1e-9,
                "docs/BENCHMARKING.md bytes/key, row {label:?} at pop {pop} (map: {map}): \
                 publishes {cell} B/key but the engine measures {expected} B/key. \
                 This table and docs/visualizer_data.json must both derive from \
                 `cargo run --release -p expanse-trie --example bytes_per_key` -- \
                 regenerate both rather than editing either by hand."
            );
        }
    }
}
/// A doc or harness may only advertise Callgrind cache columns if some
/// harness actually passes `--cache-sim=yes`.
///
/// `docs/BENCHMARKING.md` and `vs_stock.rs` both promised L1/LL/RAM columns
/// while neither Callgrind harness enabled the simulator, so a cache
/// hypothesis could be stated as if it had been measured. The columns are
/// fine to advertise once the flag is set; this asserts the two move
/// together. Same shape as the retracted-figure gate above: the repo gates
/// published values, and this gates the instrument behind them.
#[test]
fn test_cache_columns_claimed_only_if_cache_sim_enabled() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();

    let harnesses = [
        "crates/expanse-capi/benches/vs_stock.rs",
        "crates/expanse/benches/instructions.rs",
    ];
    // Only a real argument counts. The flag also appears in the retraction
    // comments explaining that it is *not* passed, and matching those would
    // let the gate declare itself satisfied by its own prose.
    let enabled = harnesses.iter().any(|h| {
        std::fs::read_to_string(root.join(h))
            .unwrap_or_else(|e| panic!("gate cannot read {h}: {e}"))
            .lines()
            .any(|l| {
                let t = l.trim_start();
                !t.starts_with("//") && t.contains("--cache-sim=yes")
            })
    });
    if enabled {
        return;
    }

    // Phrases that assert the columns exist, as opposed to naming a cache
    // level in prose. Retraction text is allowed to mention them.
    let banned = ["L1/LL/RAM count", "LL/RAM hit", "LL/RAM column"];
    let mut hits = Vec::new();
    for f in ["docs/BENCHMARKING.md"].iter().chain(harnesses.iter()) {
        let text = std::fs::read_to_string(root.join(f))
            .unwrap_or_else(|e| panic!("gate cannot read {f}: {e}"));
        for (i, line) in text.lines().enumerate() {
            let lower = line.to_ascii_lowercase();
            let retracting = lower.contains("does not emit")
                || lower.contains("not yet available")
                || lower.contains("claimed the columns");
            if !retracting && banned.iter().any(|b| line.contains(b)) {
                hits.push(format!("{f}:{}: {}", i + 1, line.trim()));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "no harness passes --cache-sim=yes, but these claim cache columns exist:\n  {}\n\
         Either pass --cache-sim=yes in a Callgrind harness or drop the claim.",
        hits.join("\n  ")
    );
}

/// `1st`, `2nd`, `3rd`, `4th`, ..., `193rd`: the ladder rows name the child
/// that triggers a promotion, derived from the capacity constant.
fn ordinal(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// The one line of the visualizer's `LADDER_SPEC` whose `type` is `ty`.
fn ladder_row<'a>(html: &'a str, ty: &str) -> &'a str {
    let start = html
        .find("const LADDER_SPEC = [")
        .expect("docs/architecture_visualizer.html must declare `const LADDER_SPEC = [`");
    let end = start
        + html[start..]
            .find("\n  ];")
            .expect("LADDER_SPEC must close with `  ];`");
    let needle = format!("type: \"{ty}\"");
    let mut rows = html[start..end].lines().filter(|l| l.contains(&needle));
    let row = rows
        .next()
        .unwrap_or_else(|| panic!("LADDER_SPEC has no row with {needle}"));
    assert!(
        rows.next().is_none(),
        "LADDER_SPEC has two rows with {needle}"
    );
    row
}

/// The node ladder the visualizer publishes -- capacities, hysteresis floors
/// and node sizes -- is derived from the engine's constants and `size_of`,
/// not from the substrings the check above accepts ("192" anywhere in the
/// page passed it while the page said BranchU was 2048 B above 180 children).
#[test]
fn test_html_ladder_matches_engine() {
    use core::mem::size_of;
    use expanse_trie::leaf::cap_class;
    use expanse_trie::node::{
        BranchB, BranchHeader, BranchL3, BranchL7, BranchU, LeafBitmap1, LeafBitmapL,
    };
    use expanse_trie::types::IMMED_PAYLOAD_BYTES;

    let html = load_html();
    let edge = size_of::<Edge>();
    let header = size_of::<BranchHeader>();
    // A map immediate keeps its keys in the edge's aux bytes: the edge minus
    // word 0 and the one-byte tag (node.rs pins aux at 8, tag at 15).
    let aux = edge - size_of::<u64>() - 1;
    let t = BITMAP_TO_UNCOMPRESSED_THRESHOLD;

    let expect = |ty: &str, parts: &[String]| {
        let row = ladder_row(&html, ty);
        for part in parts {
            assert!(
                row.contains(part.as_str()),
                "LADDER_SPEC row {ty:?} must contain {part:?} (derived from the engine \
                 constants and size_of), got:\n  {}",
                row.trim()
            );
        }
    };

    expect(
        "Immediate (Set)",
        &[
            format!("1..{IMMED_PAYLOAD_BYTES} keys ({IMMED_PAYLOAD_BYTES} / kb)"),
            format!("{edge} B edge, 0 B heap"),
        ],
    );
    expect(
        "Immediate (Map)",
        &[
            format!("1..{aux} keys ({aux} / kb)"),
            format!("{edge} B edge; 2+ keys add a value array"),
        ],
    );
    expect(
        "Root-Level Leaf",
        &[
            format!("1..{ROOT_LEAF_CAP} keys"),
            format!(
                "Set {}..{} B / Map {}..{} B",
                8 * cap_class(1),
                8 * cap_class(ROOT_LEAF_CAP),
                16 * cap_class(1),
                16 * cap_class(ROOT_LEAF_CAP)
            ),
            format!("Level-8 tree (pop = {})", ROOT_LEAF_CAP + 1),
        ],
    );
    expect(
        "Linear Leaf 1",
        &[
            format!(
                "Set {}..{LEAF1_CAP} / Map {}..{LEAF1_CAP} keys (stays down to {IMMED_PAYLOAD_BYTES} / {aux})",
                IMMED_PAYLOAD_BYTES + 1,
                aux + 1
            ),
            format!("LeafBitmap1 / LeafBitmapL (pop = {})", LEAF1_CAP + 1),
        ],
    );
    expect(
        "Linear Leaf 2..7",
        &[
            format!("(immediate cap + 1)..{LEAF_CAP} keys"),
            format!("Branch (pop = {})", LEAF_CAP + 1),
        ],
    );
    expect(
        "Bitmap Leaf (B1/L)",
        &[
            format!(
                "{}..{BRANCH_FANOUT} keys (stays down to {LEAFB1_DOWN})",
                LEAF1_CAP + 1
            ),
            format!(
                "Set {} B / Map {} B + value subarrays",
                size_of::<LeafBitmap1>(),
                size_of::<LeafBitmapL>()
            ),
            format!("LinearLeaf (pop ≤ {})", LEAFB1_DOWN - 1),
        ],
    );
    expect(
        "Branch L3",
        &[
            format!("1..{BRANCH_L3_CAP} children"),
            format!(
                "{} B ({header} B header + {BRANCH_L3_CAP} edges)",
                size_of::<BranchL3>()
            ),
            format!("BranchL7 ({} child)", ordinal(BRANCH_L3_CAP + 1)),
        ],
    );
    expect(
        "Branch L7",
        &[
            format!(
                "{}..{BRANCH_L7_CAP} children (stays down to {BRANCH_L3_CAP})",
                BRANCH_L3_CAP + 1
            ),
            format!(
                "{} B ({header} B header + {BRANCH_L7_CAP} edges)",
                size_of::<BranchL7>()
            ),
            format!("BranchB ({} child)", ordinal(BRANCH_L7_CAP + 1)),
            format!("BranchL3 (num ≤ {})", BRANCH_L3_CAP - 1),
        ],
    );
    expect(
        "Branch B",
        &[
            format!(
                "{}..{t} children (stays down to {})",
                BRANCH_L7_CAP + 1,
                BRANCHB_TO_L7_DOWN + 1
            ),
            format!("{} B node + child edge subarrays", size_of::<BranchB>()),
            format!("BranchU ({} child)", ordinal(t + 1)),
            format!("BranchL7 (num ≤ {BRANCHB_TO_L7_DOWN})"),
        ],
    );
    expect(
        "Branch U",
        &[
            format!(
                "{}..{BRANCH_FANOUT} children (stays down to {})",
                t + 1,
                PUBLISHED_BRANCHU_TO_B_DOWN + 1
            ),
            format!(
                "{} B ({} B header + {BRANCH_FANOUT} x {edge} B edges)",
                size_of::<BranchU>(),
                size_of::<BranchU>() - BRANCH_FANOUT * edge
            ),
            format!("BranchB (num ≤ {PUBLISHED_BRANCHU_TO_B_DOWN})"),
        ],
    );

    // The DAG badges and the node inspector repeat the same facts.
    for part in [
        format!("Fanout {}..{t}", BRANCH_L7_CAP + 1),
        format!("Fanout > {t}"),
        format!("{} B flat table", size_of::<BranchU>()),
        format!(
            "{} Bytes (64 B header line + {BRANCH_FANOUT} x {edge}-byte Edges)",
            size_of::<BranchU>()
        ),
        format!("{} B node (two cache lines", size_of::<BranchB>()),
        format!(
            "Set: LeafBitmap1, {} B (one line); Map: LeafBitmapL, {} B (two lines)",
            size_of::<LeafBitmap1>(),
            size_of::<LeafBitmapL>()
        ),
        "offset 15: tag (8 bits".to_string(),
        format!("{edge}-byte Edge: pointer/immediate word + {aux}-byte aux + 8-bit type tag"),
    ] {
        assert!(
            html.contains(&part),
            "docs/architecture_visualizer.html must contain {part:?} (derived from the \
             engine constants and size_of)"
        );
    }
    assert_eq!(
        edge - 1,
        15,
        "the inspector's `offset 15: tag` assumes a 16-byte Edge with the tag last"
    );
}

/// Descriptions the engine contradicts. Each entry names what the code
/// actually does; a phrase is allowed back only when the code changes to
/// make it true.
#[test]
fn test_html_has_no_contradicted_descriptions() {
    let html = load_html();
    let json = fs::read_to_string(repo_root().join("docs").join("visualizer_data.json"))
        .expect("read docs/visualizer_data.json");

    // ISA names the page may only use if crates/expanse/src uses them.
    let src_dir = repo_root().join("crates").join("expanse").join("src");
    let mut src = String::new();
    for entry in fs::read_dir(&src_dir).expect("read crates/expanse/src") {
        let path = entry.expect("dir entry").path();
        if path.extension().is_some_and(|e| e == "rs") {
            src.push_str(&fs::read_to_string(&path).expect("read source file"));
        }
    }
    let src_lower = src.to_lowercase();
    for (term, needle) in [("AVX2", "avx2"), ("_pext_u64", "_pext_u64")] {
        if !src_lower.contains(needle) {
            assert!(
                !html.contains(term),
                "docs/architecture_visualizer.html names {term:?}, which crates/expanse/src \
                 never uses (the kernels are SSE2 / NEON; BMI2 appears only as PDEP in select)"
            );
        }
    }

    for (phrase, why) in [
        (
            "3-bit",
            "the edge tag is a full byte at offset 15 (node.rs)",
        ),
        (
            "tag() & 0x07",
            "dispatch matches the whole tag byte; leaf tags run 0x05..0x0B",
        ),
        (
            "2048 B",
            "BranchU is 4160 B: a 64 B header line + 256 x 16 B edges",
        ),
        (
            "8..180",
            "BranchB holds up to BITMAP_TO_UNCOMPRESSED_THRESHOLD = 192 children",
        ),
        ("> 180", "BranchB converts to BranchU on the 193rd child"),
        (
            "8 Levels",
            "depth follows the key spread; see the engine census",
        ),
        (
            "8-level trie depth",
            "depth follows the key spread; see the engine census",
        ),
        (
            "mark-compact",
            "compact_with_index is a two-phase copy into a fresh arena",
        ),
        (
            "seq.load(Release)",
            "a load cannot have Release ordering; validate() fences then loads",
        ),
        (
            "entire trie snapshot",
            "readers validate per node, hand over hand",
        ),
    ] {
        assert!(
            !html.contains(phrase),
            "docs/architecture_visualizer.html contains {phrase:?}: {why}"
        );
    }
    // AGENTS.md section 2.2: the protocol is blocking optimistic lock
    // coupling, never lock-free or wait-free.
    for text in [html.to_lowercase(), json.to_lowercase()] {
        for phrase in [
            "wait-free",
            "lock-free &",
            "lock-free read",
            "lock-free traversal",
            "zero cas",
        ] {
            assert!(
                !text.contains(phrase),
                "the visualizer describes the read path as {phrase:?}; AGENTS.md section 2.2: \
                 readers spin on an odd version and fall back to the writer mutex after \
                 MAX_RETRIES"
            );
        }
    }
}

/// The depth census is recomputed from the engine: for each population and
/// distribution, the slot levels that hold at least one branch node.
#[test]
fn test_depth_census_matches_engine() {
    let data = load_json();
    let census = &data["depth_census"];
    assert_eq!(
        s(census, "flavor"),
        "set",
        "the census is taken on ExpanseSet"
    );
    let rows = census["rows"].as_array().expect("depth_census.rows");
    let pops: Vec<u64> = rows
        .iter()
        .map(|r| r["pop"].as_u64().expect("pop"))
        .collect();
    assert_eq!(
        pops,
        vec![1_000, 10_000, 100_000, 1_000_000],
        "the census publishes the populations the depth cards show"
    );
    for row in rows {
        let pop = row["pop"].as_u64().expect("pop") as usize;
        for dist in ["random", "sequential", "clustered"] {
            let mut set = ExpanseSet::new();
            for k in budget_keys(dist, pop) {
                set.insert(k);
            }
            let hist = set.stats().branch_depth_histogram;
            let engine: Vec<u64> = (1..hist.len())
                .rev()
                .filter(|&level| hist[level] > 0)
                .map(|level| level as u64)
                .collect();
            let published: Vec<u64> = row[dist]
                .as_array()
                .unwrap_or_else(|| panic!("depth_census pop {pop} has no {dist} list"))
                .iter()
                .map(|v| v.as_u64().expect("level"))
                .collect();
            assert_eq!(
                published, engine,
                "depth_census pop {pop} {dist}: published branch slot levels {published:?}, \
                 the engine builds branches at {engine:?} (ExpanseStats::branch_depth_histogram)"
            );
        }
    }
}
