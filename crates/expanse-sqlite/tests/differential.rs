//! Differential test: every statement runs against the virtual table `v` and
//! against an ordinary SQLite table `p` with the same schema, and the two must
//! agree on every result row, every affected-row count, every error class and,
//! after every statement, on the whole table in key order.
//!
//! Statements are drawn from a seeded xorshift64* stream over a narrow key
//! domain (so inserts collide, updates hit and ranges are non-empty) and
//! include the cases the planner treats specially: bounds of a storage class
//! the key cannot hold, non-BINARY collations, both scan directions, and
//! single-row key updates that may collide.
//!
//! Only statements that touch at most one row may fail: the virtual table has
//! no statement rollback (docs/DATABASE.md), so a multi-row statement failing
//! part-way would diverge by design rather than by defect.

use rusqlite::types::Value;
use rusqlite::{Connection, ErrorCode, params_from_iter};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len() as u64) as usize]
    }
}

/// What a statement produced: rows (for a query) or a change count, or the
/// primary error code.
#[derive(Debug, PartialEq)]
enum Outcome {
    Rows(Vec<Vec<Value>>),
    Changed(usize),
    Failed(Option<ErrorCode>),
}

fn run(conn: &Connection, sql: &str, args: &[Value]) -> Outcome {
    let mut stmt = conn
        .prepare(sql)
        .unwrap_or_else(|e| panic!("prepare {sql}: {e}"));
    if stmt.readonly() {
        let n = stmt.column_count();
        let rows = stmt.query_map(params_from_iter(args), |r| {
            (0..n)
                .map(|i| r.get::<_, Value>(i))
                .collect::<Result<Vec<_>, _>>()
        });
        match rows.and_then(|it| it.collect::<Result<Vec<_>, _>>()) {
            Ok(rows) => Outcome::Rows(rows),
            Err(e) => Outcome::Failed(e.sqlite_error_code()),
        }
    } else {
        match stmt.execute(params_from_iter(args)) {
            Ok(n) => Outcome::Changed(n),
            Err(e) => Outcome::Failed(e.sqlite_error_code()),
        }
    }
}

/// Runs `sql` (with `{t}` standing for the table) on both tables.
fn both(conn: &Connection, sql: &str, args: &[Value], sorted: bool, stats: &mut Stats) {
    let mut a = run(conn, &sql.replace("{t}", "v"), args);
    let mut b = run(conn, &sql.replace("{t}", "p"), args);
    if sorted {
        for o in [&mut a, &mut b] {
            if let Outcome::Rows(rows) = o {
                rows.sort_by(|x, y| format!("{x:?}").cmp(&format!("{y:?}")));
            }
        }
    }
    assert_eq!(a, b, "{sql} {args:?}");
    match a {
        Outcome::Rows(r) => stats.rows += r.len(),
        Outcome::Changed(n) => stats.changed += n,
        Outcome::Failed(_) => stats.failed += 1,
    }
}

fn same_contents(conn: &Connection) {
    let q = "SELECT key, value FROM {t} ORDER BY key";
    assert_eq!(
        run(conn, &q.replace("{t}", "v"), &[]),
        run(conn, &q.replace("{t}", "p"), &[]),
        "table contents diverged"
    );
}

#[derive(Default, Debug)]
struct Stats {
    rows: usize,
    changed: usize,
    failed: usize,
}

const RANGE_OPS: [&str; 4] = [">", ">=", "<", "<="];

fn int_key(r: &mut Rng) -> Value {
    Value::Integer(match r.below(10) {
        0 => *r.pick(&[i64::MIN, i64::MAX, i64::MIN + 1, i64::MAX - 1]),
        _ => r.below(80) as i64 - 40,
    })
}

/// A bound for the integer key: usually an integer, sometimes a REAL or TEXT
/// the planner must treat as "no bound".
fn int_bound(r: &mut Rng) -> Value {
    match r.below(12) {
        0 => Value::Real(r.below(80) as f64 - 40.5),
        1 => Value::Real((r.below(80) as i64 - 40) as f64),
        2 => Value::Text(format!("{}", r.below(80) as i64 - 40)),
        _ => int_key(r),
    }
}

fn int_val(r: &mut Rng) -> Value {
    Value::Integer(r.next() as i64 >> r.below(64))
}

fn int_round(seed: u64, ops: usize) -> Stats {
    let conn = Connection::open_in_memory().unwrap();
    expanse_sqlite::register_all(&conn).unwrap();
    conn.execute_batch(
        "CREATE VIRTUAL TABLE v USING expanse_map;
         CREATE TABLE p(key INTEGER PRIMARY KEY NOT NULL, value INTEGER);",
    )
    .unwrap();
    let mut r = Rng(seed);
    let mut st = Stats::default();
    for _ in 0..ops {
        let (k, k2) = (int_key(&mut r), int_key(&mut r));
        match r.below(12) {
            0..=2 => both(
                &conn,
                "INSERT INTO {t}(key, value) VALUES (?1, ?2)",
                &[k, int_val(&mut r)],
                false,
                &mut st,
            ),
            3 => both(
                &conn,
                "UPDATE {t} SET value = ?2 WHERE key = ?1",
                &[k, int_val(&mut r)],
                false,
                &mut st,
            ),
            4 => both(
                &conn,
                "UPDATE {t} SET key = ?2 WHERE key = ?1",
                &[k, k2],
                false,
                &mut st,
            ),
            5 => both(
                &conn,
                "DELETE FROM {t} WHERE key = ?1",
                &[k],
                false,
                &mut st,
            ),
            6 => both(
                &conn,
                "DELETE FROM {t} WHERE key >= ?1 AND key < ?1 + 3",
                &[k],
                false,
                &mut st,
            ),
            7 => both(
                &conn,
                "UPDATE {t} SET value = ?2 WHERE key > ?1",
                &[int_bound(&mut r), int_val(&mut r)],
                false,
                &mut st,
            ),
            8 => both(
                &conn,
                "SELECT key, value FROM {t} WHERE key = ?1",
                &[int_bound(&mut r)],
                false,
                &mut st,
            ),
            9 => {
                let (o1, o2) = (r.pick(&RANGE_OPS), r.pick(&RANGE_OPS));
                let dir = r.pick(&["ASC", "DESC"]);
                let sql = format!(
                    "SELECT key, value FROM {{t}} WHERE key {o1} ?1 AND key {o2} ?2 ORDER BY key {dir}"
                );
                both(
                    &conn,
                    &sql,
                    &[int_bound(&mut r), int_bound(&mut r)],
                    false,
                    &mut st,
                );
            }
            10 => {
                let o1 = r.pick(&RANGE_OPS);
                // No ORDER BY: compared as a set.
                let sql = format!("SELECT key, value FROM {{t}} WHERE key {o1} ?1");
                both(&conn, &sql, &[int_bound(&mut r)], true, &mut st);
            }
            _ => both(
                &conn,
                "SELECT count(*), total(value) FROM {t} WHERE key BETWEEN ?1 AND ?2",
                &[k, k2],
                false,
                &mut st,
            ),
        }
        same_contents(&conn);
    }
    st
}

fn str_key(r: &mut Rng) -> Value {
    // A three-letter alphabet with an uppercase letter, so NOCASE ranges
    // differ from BINARY ones, and the empty string.
    let len = r.below(5) as usize;
    Value::Text((0..len).map(|_| *r.pick(&['a', 'B', 'b'])).collect())
}

fn str_bound(r: &mut Rng) -> Value {
    match r.below(12) {
        0 => Value::Integer(r.below(10) as i64),
        1 => match str_key(r) {
            // A bound with a NUL in it: no stored key holds one.
            Value::Text(t) => Value::Text(format!("{t}\0b")),
            v => v,
        },
        _ => str_key(r),
    }
}

fn str_val(r: &mut Rng) -> Value {
    match r.below(5) {
        0 => Value::Null,
        1 => Value::Integer(r.next() as i64),
        2 => Value::Real((r.below(1000) as f64) / 8.0),
        3 => Value::Text(format!("t{}", r.below(100))),
        _ => Value::Blob((0..r.below(6)).map(|i| i as u8).collect()),
    }
}

fn str_round(seed: u64, ops: usize) -> Stats {
    let conn = Connection::open_in_memory().unwrap();
    expanse_sqlite::register_all(&conn).unwrap();
    conn.execute_batch(
        "CREATE VIRTUAL TABLE v USING expanse_strmap;
         CREATE TABLE p(key TEXT PRIMARY KEY NOT NULL, value) WITHOUT ROWID;",
    )
    .unwrap();
    let mut r = Rng(seed);
    let mut st = Stats::default();
    for _ in 0..ops {
        let (k, k2) = (str_key(&mut r), str_key(&mut r));
        match r.below(12) {
            0..=2 => both(
                &conn,
                "INSERT INTO {t}(key, value) VALUES (?1, ?2)",
                &[k, str_val(&mut r)],
                false,
                &mut st,
            ),
            3 => both(
                &conn,
                "UPDATE {t} SET value = ?2 WHERE key = ?1",
                &[k, str_val(&mut r)],
                false,
                &mut st,
            ),
            4 => both(
                &conn,
                "UPDATE {t} SET key = ?2 WHERE key = ?1",
                &[k, k2],
                false,
                &mut st,
            ),
            5 => both(
                &conn,
                "DELETE FROM {t} WHERE key = ?1",
                &[k],
                false,
                &mut st,
            ),
            6 => both(
                &conn,
                "DELETE FROM {t} WHERE key > ?1 AND key <= ?2",
                &[str_bound(&mut r), str_bound(&mut r)],
                false,
                &mut st,
            ),
            7 => both(
                &conn,
                "SELECT key, value FROM {t} WHERE key = ?1",
                &[str_bound(&mut r)],
                false,
                &mut st,
            ),
            8 => {
                let (o1, o2) = (r.pick(&RANGE_OPS), r.pick(&RANGE_OPS));
                let dir = r.pick(&["ASC", "DESC"]);
                let sql = format!(
                    "SELECT key, value FROM {{t}} WHERE key {o1} ?1 AND key {o2} ?2 ORDER BY key {dir}"
                );
                both(
                    &conn,
                    &sql,
                    &[str_bound(&mut r), str_bound(&mut r)],
                    false,
                    &mut st,
                );
            }
            9 => {
                // A non-BINARY collation must not narrow the scan.
                let o1 = r.pick(&RANGE_OPS);
                let sql = format!(
                    "SELECT key, value FROM {{t}} WHERE key {o1} ?1 COLLATE NOCASE ORDER BY key"
                );
                both(&conn, &sql, &[str_key(&mut r)], false, &mut st);
            }
            10 => both(
                &conn,
                "SELECT key FROM {t} WHERE key = ?1 COLLATE NOCASE ORDER BY key",
                &[k],
                false,
                &mut st,
            ),
            _ => {
                let o1 = r.pick(&RANGE_OPS);
                let sql = format!("SELECT key, value FROM {{t}} WHERE key {o1} ?1");
                both(&conn, &sql, &[str_bound(&mut r)], true, &mut st);
            }
        }
        same_contents(&conn);
    }
    st
}

const SEEDS: [u64; 4] = [
    0x9E37_79B9_7F4A_7C15,
    0xD1B5_4A32_D192_ED03,
    0x2545_F491_4F6C_DD1D,
    7,
];
const OPS: usize = 3000;

#[test]
fn expanse_map_matches_a_plain_table() {
    for seed in SEEDS {
        let st = int_round(seed, OPS);
        // Each class of outcome happened, so no arm is vacuous.
        assert!(
            st.rows > 1000 && st.changed > 500 && st.failed > 20,
            "seed {seed:#x}: {st:?}"
        );
    }
}

#[test]
fn expanse_strmap_matches_a_plain_table() {
    for seed in SEEDS {
        let st = str_round(seed, OPS);
        assert!(
            st.rows > 1000 && st.changed > 500 && st.failed > 20,
            "seed {seed:#x}: {st:?}"
        );
    }
}
