//! The behaviour the differential test cannot see: the query plan SQLite
//! chose, refusals, column naming, and where a table's rows live.

use rusqlite::{Connection, ErrorCode, params};

fn conn() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    expanse_sqlite::register_all(&c).unwrap();
    c
}

/// `EXPLAIN QUERY PLAN` rows, joined.
fn plan(c: &Connection, sql: &str) -> String {
    let mut stmt = c.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    rows.join(" | ")
}

#[test]
fn the_planner_choice_reaches_sqlite() {
    let c = conn();
    c.execute_batch(
        "CREATE VIRTUAL TABLE m USING expanse_map;
         CREATE VIRTUAL TABLE s USING expanse_strmap;",
    )
    .unwrap();
    // idxNum 1: point lookup.
    assert!(plan(&c, "SELECT * FROM m WHERE key = 5").contains("VIRTUAL TABLE INDEX 1:"));
    // idxNum 2|4 (inclusive lower) | 8 (exclusive upper) = 14.
    assert!(
        plan(&c, "SELECT * FROM m WHERE key >= 1 AND key < 9").contains("VIRTUAL TABLE INDEX 14:")
    );
    // ORDER BY key DESC is consumed: idxNum 32, no sorter.
    let desc = plan(&c, "SELECT * FROM s ORDER BY key DESC");
    assert!(desc.contains("VIRTUAL TABLE INDEX 32:"), "{desc}");
    assert!(!desc.contains("TEMP B-TREE"), "{desc}");
    // ORDER BY value is not.
    assert!(plan(&c, "SELECT * FROM s ORDER BY value").contains("TEMP B-TREE"));
    // A NOCASE range does not bound the scan.
    assert!(
        plan(&c, "SELECT * FROM s WHERE key > 'a' COLLATE NOCASE")
            .contains("VIRTUAL TABLE INDEX 0:")
    );
    // A range on the value column does not either.
    assert!(plan(&c, "SELECT * FROM m WHERE value > 3").contains("VIRTUAL TABLE INDEX 0:"));
}

#[test]
fn refusals_leave_the_table_unchanged() {
    let c = conn();
    c.execute_batch(
        "CREATE VIRTUAL TABLE m USING expanse_map;
         CREATE VIRTUAL TABLE s USING expanse_strmap;
         INSERT INTO m VALUES (1, 10);
         INSERT INTO s VALUES ('a', 'x');",
    )
    .unwrap();
    let code = |sql: &str| c.execute(sql, []).unwrap_err().sqlite_error_code();
    assert_eq!(
        code("INSERT INTO m VALUES (1, 11)"),
        Some(ErrorCode::ConstraintViolation)
    );
    assert_eq!(
        code("INSERT INTO m VALUES (NULL, 11)"),
        Some(ErrorCode::ConstraintViolation)
    );
    assert_eq!(
        code("INSERT INTO m VALUES ('one', 11)"),
        Some(ErrorCode::TypeMismatch)
    );
    assert_eq!(
        code("INSERT INTO m VALUES (2, 1.5)"),
        Some(ErrorCode::TypeMismatch)
    );
    assert_eq!(
        code("INSERT INTO m VALUES (2, NULL)"),
        Some(ErrorCode::TypeMismatch)
    );
    assert_eq!(
        code("UPDATE m SET value = 'x' WHERE key = 1"),
        Some(ErrorCode::TypeMismatch)
    );
    assert_eq!(
        code("INSERT INTO s VALUES ('a', 1)"),
        Some(ErrorCode::ConstraintViolation)
    );
    assert_eq!(
        code("INSERT INTO s VALUES (7, 1)"),
        Some(ErrorCode::TypeMismatch)
    );
    assert_eq!(
        code("INSERT INTO s VALUES (char(97, 0, 98), 1)"),
        Some(ErrorCode::TypeMismatch)
    );
    let m: (i64, i64, i64) = c
        .query_row("SELECT count(*), min(key), max(value) FROM m", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert_eq!(m, (1, 1, 10));
    let s: (i64, String) = c
        .query_row("SELECT count(*), max(value) FROM s", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(s, (1, "x".to_owned()));
}

#[test]
fn module_arguments_name_the_columns() {
    let c = conn();
    c.execute_batch(
        "CREATE VIRTUAL TABLE routes USING expanse_strmap(ip_prefix TEXT PRIMARY KEY, gateway_id INTEGER);
         INSERT INTO routes (ip_prefix, gateway_id) VALUES ('192.168.1.0/24', 101), ('192.168.2.0/24', 102), ('10.0.0.0/8', 7);",
    )
    .unwrap();
    let gw: i64 = c
        .query_row(
            "SELECT gateway_id FROM routes WHERE ip_prefix = '192.168.1.0/24'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(gw, 101);
    let n: i64 = c
        .query_row(
            "SELECT count(*) FROM routes WHERE ip_prefix >= '192.168.' AND ip_prefix < '192.169.'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 2);
    for bad in [
        "CREATE VIRTUAL TABLE x USING expanse_map(only_one)",
        "CREATE VIRTUAL TABLE x USING expanse_map(a, b, c)",
        "CREATE VIRTUAL TABLE x USING expanse_map(\"a b\", c)",
        "CREATE VIRTUAL TABLE x USING expanse_map(1a, c)",
    ] {
        assert!(c.execute_batch(bad).is_err(), "{bad} was accepted");
    }
}

#[test]
fn rows_survive_a_schema_reload_and_drop_with_the_table() {
    let path =
        std::env::temp_dir().join(format!("expanse-sqlite-reload-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    {
        let a = Connection::open(&path).unwrap();
        expanse_sqlite::register_all(&a).unwrap();
        a.execute_batch(
            "CREATE VIRTUAL TABLE m USING expanse_map;
             INSERT INTO m VALUES (1, 10), (2, 20);",
        )
        .unwrap();
        // Another connection changes the schema; `a` reloads its schema on its
        // next statement, which disconnects and reconnects `m`.
        let b = Connection::open(&path).unwrap();
        expanse_sqlite::register_all(&b).unwrap();
        b.execute_batch("CREATE TABLE other(x)").unwrap();
        let n: i64 = a
            .query_row("SELECT coalesce(sum(value), 0) FROM m", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 30, "rows lost across a schema reload");
        // `b` sees the table but not `a`'s rows: they are per connection.
        let n: i64 = b
            .query_row("SELECT count(*) FROM m", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        // DROP removes the rows; a new table of the same name starts empty.
        a.execute_batch("DROP TABLE m; CREATE VIRTUAL TABLE m USING expanse_map;")
            .unwrap();
        let n: i64 = a
            .query_row("SELECT count(*) FROM m", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn a_scan_survives_writes_driven_by_itself() {
    let c = conn();
    c.execute_batch("CREATE VIRTUAL TABLE m USING expanse_map;")
        .unwrap();
    let mut ins = c.prepare("INSERT INTO m VALUES (?1, ?2)").unwrap();
    for k in 0..1000i64 {
        ins.execute(params![k, k]).unwrap();
    }
    // Deletes every even key from inside a range scan of the same table.
    let n = c
        .execute("DELETE FROM m WHERE key >= 100 AND key % 2 = 0", [])
        .unwrap();
    assert_eq!(n, 450);
    // Moves keys upward while scanning upward: each row moves exactly once.
    let n = c
        .execute("UPDATE m SET key = key + 5000 WHERE key < 100", [])
        .unwrap();
    assert_eq!(n, 100);
    let (cnt, lo, hi): (i64, i64, i64) = c
        .query_row("SELECT count(*), min(key), max(key) FROM m", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert_eq!((cnt, lo, hi), (550, 101, 5099));
}

#[test]
fn the_registered_backend_is_reported() {
    let c = conn();
    let b: String = c
        .query_row("SELECT expanse_sqlite_backend()", [], |r| r.get(0))
        .unwrap();
    assert_eq!(b, expanse_sqlite::BACKEND);
    let want = if cfg!(feature = "ablation-btree-backend") {
        "btree"
    } else {
        "expanse"
    };
    assert_eq!(b, want);
}

#[test]
fn a_large_ordered_scan_is_complete() {
    let c = conn();
    c.execute_batch("CREATE VIRTUAL TABLE m USING expanse_map;")
        .unwrap();
    let tx = c.unchecked_transaction().unwrap();
    {
        let mut ins = tx.prepare("INSERT INTO m VALUES (?1, ?2)").unwrap();
        // Spread keys across the signed range, negative half included.
        for i in 0..100_000i64 {
            ins.execute(params![(i - 50_000) * 92_233_720_368, i])
                .unwrap();
        }
    }
    tx.commit().unwrap();
    let mut stmt = c.prepare("SELECT key, value FROM m ORDER BY key").unwrap();
    let mut prev: Option<i64> = None;
    let mut n = 0i64;
    let mut rows = stmt.query([]).unwrap();
    while let Some(r) = rows.next().unwrap() {
        let (k, v): (i64, i64) = (r.get(0).unwrap(), r.get(1).unwrap());
        assert!(prev.is_none_or(|p| p < k), "out of order at {k}");
        assert_eq!(v, n);
        prev = Some(k);
        n += 1;
    }
    assert_eq!(n, 100_000);
}

/// Rows the scans of `table` returned while running `sql`.
fn visited_by(c: &Connection, table: &str, sql: &str) -> i64 {
    let at = |c: &Connection| -> i64 {
        c.query_row("SELECT expanse_sqlite_rows_visited(?1)", [table], |r| {
            r.get(0)
        })
        .unwrap()
    };
    let before = at(c);
    let mut stmt = c.prepare(sql).unwrap();
    let mut rows = stmt.query([]).unwrap();
    while rows.next().unwrap().is_some() {}
    drop(rows);
    at(c) - before
}

#[test]
fn a_scan_reads_no_row_outside_its_plan() {
    // Every constraint is re-checked by SQLite, so an over-wide scan still
    // returns the right rows: only the visit count can see it.
    let c = conn();
    c.execute_batch(
        "CREATE VIRTUAL TABLE m USING expanse_map;
         CREATE VIRTUAL TABLE s USING expanse_strmap;",
    )
    .unwrap();
    for k in 0..100i64 {
        c.execute("INSERT INTO m VALUES (?1, ?1)", [k]).unwrap();
        c.execute("INSERT INTO s VALUES (printf('k%03d', ?1), ?1)", [k])
            .unwrap();
    }
    let cases: [(&str, &str, i64); 10] = [
        ("m", "SELECT * FROM m WHERE key = 42", 1),
        ("m", "SELECT * FROM m WHERE key = 1000", 0),
        ("m", "SELECT * FROM m WHERE key >= 10 AND key < 20", 10),
        (
            "m",
            "SELECT * FROM m WHERE key > 10 AND key <= 20 ORDER BY key DESC",
            10,
        ),
        ("m", "SELECT * FROM m WHERE key > 89", 10),
        ("m", "SELECT * FROM m WHERE key < 5 ORDER BY key DESC", 5),
        ("s", "SELECT * FROM s WHERE key = 'k042'", 1),
        (
            "s",
            "SELECT * FROM s WHERE key >= 'k010' AND key < 'k020'",
            10,
        ),
        // No usable bound: every row.
        ("s", "SELECT * FROM s WHERE key > 'K' COLLATE NOCASE", 100),
        ("m", "SELECT * FROM m WHERE key > 2.5", 100),
    ];
    for (table, sql, want) in cases {
        assert_eq!(visited_by(&c, table, sql), want, "{sql}");
    }
    let none: Option<i64> = c
        .query_row("SELECT expanse_sqlite_rows_visited('nope')", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(none, None);
}
