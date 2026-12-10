//! Loads the `loadable` build of this crate into a separate SQLite and uses it.
//!
//! The tests register the modules directly through the Rust API, so they
//! never reach the extension entry point. This does: it opens a connection on
//! this build's own bundled SQLite and calls `sqlite3_load_extension` on the
//! cdylib, which enters `sqlite3_extension_init` through the API table as the
//! `sqlite3` shell's `.load` does.
//!
//! ```sh
//! cargo build --release --no-default-features --features loadable
//! cargo run --example load_extension -- target/release/libexpanse_sqlite.so
//! ```
//!
//! The host SQLite must be at least the version the extension was compiled
//! against (3.45.3 for `libsqlite3-sys` 0.40); an older one is refused at load.
//! Exits non-zero, naming each failed check (AGENTS.md 8.1).

use rusqlite::{Connection, LoadExtensionGuard};

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: load_extension <path to the loadable cdylib>");
        std::process::exit(2);
    };
    match run(&path) {
        Ok((checks, failures)) if failures.is_empty() => {
            println!(
                "load_extension: {checks} checks passed against SQLite {}",
                rusqlite::version()
            );
        }
        Ok((_, failures)) => {
            for f in failures {
                eprintln!("load_extension: FAILED {f}");
            }
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("load_extension: {e}");
            std::process::exit(1);
        }
    }
}

fn run(path: &str) -> rusqlite::Result<(usize, Vec<String>)> {
    let conn = Connection::open_in_memory()?;
    // SAFETY: loads a library this repository built from source; the guard
    // disables extension loading again when it drops.
    unsafe {
        let _guard = LoadExtensionGuard::new(&conn)?;
        conn.load_extension(path, None::<&str>)?;
    }
    let mut checks = 0;
    let mut failures = Vec::new();
    let mut check = |label: &str, got: String, want: String| {
        checks += 1;
        if got != want {
            failures.push(format!("{label}: got {got}, want {want}"));
        }
    };

    let backend: String = conn.query_row("SELECT expanse_sqlite_backend()", [], |r| r.get(0))?;
    check("backend", backend, "expanse".into());

    conn.execute_batch("CREATE VIRTUAL TABLE m USING expanse_map;")?;
    {
        let mut ins = conn.prepare("INSERT INTO m VALUES (?1, ?2)")?;
        for k in -50i64..50 {
            ins.execute([k, k * k])?;
        }
    }
    let v: i64 = conn.query_row("SELECT value FROM m WHERE key = -7", [], |r| r.get(0))?;
    check("point lookup", v.to_string(), "49".into());
    let desc: Vec<i64> = conn
        .prepare("SELECT key FROM m WHERE key > 40 ORDER BY key DESC")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    check(
        "descending range",
        format!("{desc:?}"),
        format!("{:?}", (41..50).rev().collect::<Vec<i64>>()),
    );
    conn.execute_batch("DELETE FROM m WHERE key < 0; UPDATE m SET value = 0 WHERE key = 3;")?;
    let (n, sum): (i64, i64) = conn.query_row("SELECT count(*), sum(value) FROM m", [], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })?;
    let want: i64 = (0..50i64).map(|k| k * k).sum::<i64>() - 9;
    check(
        "after delete and update",
        format!("{n} {sum}"),
        format!("50 {want}"),
    );

    conn.execute_batch(
        "CREATE VIRTUAL TABLE s USING expanse_strmap(prefix, gateway);
         INSERT INTO s VALUES ('192.168.1.0/24', 101), ('192.168.2.0/24', x'0102'), ('10.0.0.0/8', NULL);",
    )?;
    let rows: Vec<String> = conn
        .prepare("SELECT prefix, quote(gateway) FROM s WHERE prefix >= '192.168.' AND prefix < '192.169.' ORDER BY prefix")?
        .query_map([], |r| Ok(format!("{}={}", r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<_, _>>()?;
    check(
        "prefix range",
        rows.join(","),
        "192.168.1.0/24=101,192.168.2.0/24=X'0102'".into(),
    );
    let dup = conn
        .execute("INSERT INTO s VALUES ('10.0.0.0/8', 1)", [])
        .map_err(|e| e.sqlite_error_code());
    check(
        "duplicate key",
        format!("{dup:?}"),
        format!(
            "{:?}",
            Err::<usize, _>(Some(rusqlite::ErrorCode::ConstraintViolation))
        ),
    );
    Ok((checks, failures))
}
