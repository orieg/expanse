//! The virtual-table glue: xCreate/xConnect, xBestIndex, xFilter/xNext,
//! xUpdate, generic over a [`Store`].
//!
//! Tables are declared `WITHOUT ROWID` with the key as the single-column
//! PRIMARY KEY, so xUpdate receives keys rather than rowids and xRowid is
//! never called.
//!
//! # Where the rows live
//!
//! A table's rows belong to the connection that registered the module, held
//! in that module's [`Registry`] under `(schema, table)`. The vtab object
//! SQLite holds is a handle to them, not their owner: SQLite may disconnect
//! and reconnect a virtual table (a schema reload after another connection
//! changes the schema does), and a reconnect finds the rows again. `DROP
//! TABLE` (xDestroy) removes them. Nothing is persisted to the database file;
//! another connection, or the same file reopened, sees an empty table.
//!
//! # Mutation during a scan
//!
//! A cursor holds the key of its current row, never a position in the trie,
//! and steps by seeking past that key. A write between two steps, which an
//! `UPDATE` or `DELETE` driven by the same scan produces, therefore cannot
//! leave it dangling.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_int};
use std::ops::Bound;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::types::{ToSqlOutput, ValueRef};
use rusqlite::vtab::{
    Context, CreateVTab, Filters, IndexConstraintOp, IndexInfo, Inserts, UpdateVTab, Updates, VTab,
    VTabConnection, VTabCursor, VTabKind, sqlite3_vtab, sqlite3_vtab_cursor,
};
use rusqlite::{Error, Result, ffi};

use crate::plan::{self, Constraint, Op, Plan};
use crate::store::{Refusal, Store};

/// One table: its rows, and a count of the rows its scans have returned.
pub struct Table<S> {
    store: Mutex<S>,
    /// Rows every cursor on this table has positioned on, the terminating
    /// out-of-range step excluded. A scan wider than its plan shows here and
    /// nowhere else: SQLite re-checks every constraint, so the rows a query
    /// returns stay right however much the cursor over-reads.
    visited: AtomicU64,
}

impl<S: Store> Table<S> {
    fn new() -> Self {
        Table {
            store: Mutex::new(S::empty()),
            visited: AtomicU64::new(0),
        }
    }
}

/// One table, shared by its vtab object, its open cursors and the registry.
type Rows<S> = Arc<Table<S>>;
/// Tables by `(schema, table)`.
type Tables<S> = HashMap<(String, String), Rows<S>>;

/// The rows of every table one module registration created, by
/// `(schema, table)`.
pub struct Registry<S: Store> {
    tables: Mutex<Tables<S>>,
}

impl<S: Store> Default for Registry<S> {
    fn default() -> Self {
        Registry {
            tables: Mutex::new(HashMap::new()),
        }
    }
}

impl<S: Store> Registry<S> {
    fn tables(&self) -> MutexGuard<'_, Tables<S>> {
        // A poisoned lock means a panic mid-write; the map itself is intact.
        self.tables.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Rows the scans of `schema.table` have returned so far, or `None` if
    /// this registry holds no such table.
    #[must_use]
    pub fn rows_visited(&self, schema: &str, table: &str) -> Option<u64> {
        self.tables()
            .get(&(schema.to_owned(), table.to_owned()))
            .map(|t| t.visited.load(Ordering::Relaxed))
    }
}

/// The module's client data: the registry, shared by every table it creates.
pub type Aux<S> = Arc<Registry<S>>;

/// One virtual table.
#[repr(C)]
pub struct ExpanseVTab<S: Store> {
    /// SQLite's base object. Must be first.
    base: sqlite3_vtab,
    rows: Rows<S>,
    registry: Aux<S>,
    /// `(schema, table)`: the registry key.
    name: (String, String),
    /// The declared column names, for error messages.
    columns: (String, String),
}

fn lock<S>(m: &Mutex<S>) -> MutexGuard<'_, S> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn fail(code: c_int, msg: impl Into<String>) -> Error {
    Error::SqliteFailure(ffi::Error::new(code), Some(msg.into()))
}

fn refused(r: Refusal) -> Error {
    match r {
        Refusal::NullKey => fail(
            ffi::SQLITE_CONSTRAINT_NOTNULL,
            "NOT NULL constraint failed: key",
        ),
        Refusal::Mismatch(why) => fail(ffi::SQLITE_MISMATCH, why),
    }
}

/// A column name from a module argument: its first word, an identifier.
fn column_name(arg: &[u8]) -> Result<String> {
    let s = std::str::from_utf8(arg)
        .map_err(|_| fail(ffi::SQLITE_ERROR, "column name is not UTF-8"))?;
    let word = s.split_whitespace().next().unwrap_or("");
    let ok = word
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if ok {
        Ok(word.to_owned())
    } else {
        Err(fail(
            ffi::SQLITE_ERROR,
            format!("invalid column name {s:?}"),
        ))
    }
}

impl<S: Store> ExpanseVTab<S> {
    fn open_table(
        aux: Option<&Aux<S>>,
        db: &[u8],
        table: &[u8],
        args: &[&[u8]],
        fresh: bool,
    ) -> Result<(Cow<'static, CStr>, Self)> {
        let registry = aux
            .cloned()
            .ok_or_else(|| fail(ffi::SQLITE_ERROR, "module registered without its registry"))?;
        let (key, value) = match args {
            [] => ("key".to_owned(), "value".to_owned()),
            [k, v] => (column_name(k)?, column_name(v)?),
            _ => {
                return Err(fail(
                    ffi::SQLITE_ERROR,
                    "expected no arguments or two column names (key, value)",
                ));
            }
        };
        let schema = format!(
            "CREATE TABLE x(\"{key}\" {} PRIMARY KEY NOT NULL, \"{value}\" {}) WITHOUT ROWID",
            S::KEY_TYPE,
            S::VALUE_TYPE
        );
        let name = (
            String::from_utf8_lossy(db).into_owned(),
            String::from_utf8_lossy(table).into_owned(),
        );
        let rows = {
            let mut tables = registry.tables();
            if fresh {
                let rows = Arc::new(Table::new());
                tables.insert(name.clone(), Arc::clone(&rows));
                rows
            } else {
                Arc::clone(
                    tables
                        .entry(name.clone())
                        .or_insert_with(|| Arc::new(Table::new())),
                )
            }
        };
        let sql = CString::new(schema).map_err(|_| fail(ffi::SQLITE_ERROR, "NUL in schema"))?;
        Ok((
            Cow::Owned(sql),
            ExpanseVTab {
                base: sqlite3_vtab::default(),
                rows,
                registry,
                name,
                columns: (key, value),
            },
        ))
    }

    fn duplicate(&self) -> Error {
        fail(
            ffi::SQLITE_CONSTRAINT_PRIMARYKEY,
            format!(
                "UNIQUE constraint failed: {}.{}",
                self.name.1, self.columns.0
            ),
        )
    }

    /// Inserts a row that must not exist yet.
    fn insert_new(&self, key_arg: ValueRef<'_>, val_arg: ValueRef<'_>) -> Result<()> {
        let k = S::key_for_write(key_arg).map_err(refused)?;
        let v = S::val_for_write(val_arg).map_err(refused)?;
        let mut rows = lock(&self.rows.store);
        if rows.get(&k).is_some() {
            return Err(self.duplicate());
        }
        rows.put(k, v);
        Ok(())
    }
}

// SAFETY: `ExpanseVTab` is `#[repr(C)]` with `sqlite3_vtab` as its first
// field, which is the layout rusqlite casts the `sqlite3_vtab *` to.
unsafe impl<'vtab, S: Store> VTab<'vtab> for ExpanseVTab<S> {
    type Aux = Aux<S>;
    type Cursor = ExpanseCursor<S>;

    fn connect(
        _db: &mut VTabConnection,
        aux: Option<&Self::Aux>,
        _module: &[u8],
        db: &[u8],
        table: &[u8],
        args: &[&[u8]],
    ) -> Result<(Cow<'static, CStr>, Self)> {
        Self::open_table(aux, db, table, args, false)
    }

    fn best_index(&self, info: &mut IndexInfo) -> Result<bool> {
        let mut cons = Vec::new();
        for c in info.constraints() {
            let op = match c.operator() {
                IndexConstraintOp::SQLITE_INDEX_CONSTRAINT_EQ => Op::Eq,
                IndexConstraintOp::SQLITE_INDEX_CONSTRAINT_GT => Op::Gt,
                IndexConstraintOp::SQLITE_INDEX_CONSTRAINT_GE => Op::Ge,
                IndexConstraintOp::SQLITE_INDEX_CONSTRAINT_LT => Op::Lt,
                IndexConstraintOp::SQLITE_INDEX_CONSTRAINT_LE => Op::Le,
                _ => Op::Other,
            };
            cons.push(Constraint {
                column: c.column(),
                op,
                usable: c.is_usable(),
                binary: false,
            });
        }
        for (i, c) in cons.iter_mut().enumerate() {
            if c.op != Op::Other && c.column == plan::KEY_COLUMN {
                c.binary = info.collation(i)?.eq_ignore_ascii_case("BINARY");
            }
        }
        let order: Vec<(i32, bool)> = info
            .order_bys()
            .map(|o| (o.column(), o.is_order_by_desc()))
            .collect();
        let n = lock(&self.rows.store).len();
        let choice = plan::choose(&cons, &order, n);
        for &(i, argv) in &choice.argv {
            let mut usage = info.constraint_usage(i);
            usage.set_argv_index(argv);
            usage.set_omit(false);
        }
        info.set_idx_num(choice.plan.idx_num());
        info.set_order_by_consumed(choice.order_consumed && !order.is_empty());
        info.set_estimated_rows(choice.rows);
        info.set_estimated_cost(choice.cost);
        if choice.plan.eq {
            info.set_idx_flags(rusqlite::vtab::IndexFlags::SQLITE_INDEX_SCAN_UNIQUE);
        }
        Ok(true)
    }

    fn open(&'vtab mut self) -> Result<ExpanseCursor<S>> {
        Ok(ExpanseCursor {
            base: sqlite3_vtab_cursor::default(),
            rows: Arc::clone(&self.rows),
            lo: Bound::Unbounded,
            hi: Bound::Unbounded,
            desc: false,
            row: None,
        })
    }
}

impl<'vtab, S: Store> CreateVTab<'vtab> for ExpanseVTab<S> {
    const KIND: VTabKind = VTabKind::Default;

    fn create(
        _db: &mut VTabConnection,
        aux: Option<&Self::Aux>,
        _module: &[u8],
        db: &[u8],
        table: &[u8],
        args: &[&[u8]],
    ) -> Result<(Cow<'static, CStr>, Self)> {
        Self::open_table(aux, db, table, args, true)
    }

    fn destroy(&self) -> Result<()> {
        self.registry.tables().remove(&self.name);
        Ok(())
    }
}

impl<'vtab, S: Store> UpdateVTab<'vtab> for ExpanseVTab<S> {
    fn delete(&mut self, pk: ValueRef<'_>) -> Result<()> {
        // A key that cannot be stored cannot be present.
        if let Some(k) = S::key_for_seek(pk) {
            lock(&self.rows.store).delete(&k);
        }
        Ok(())
    }

    fn insert(&mut self, args: &Inserts<'_>) -> Result<i64> {
        // args: [NULL, new PK, key column, value column].
        self.insert_new(args[2].get_raw(), args[3].get_raw())?;
        Ok(0)
    }

    fn update(&mut self, args: &Updates<'_>) -> Result<()> {
        // args: [old PK, new PK, key column, value column].
        let old = S::key_for_seek(args[0].get_raw());
        let new = S::key_for_write(args[2].get_raw()).map_err(refused)?;
        let val = S::val_for_write(args[3].get_raw()).map_err(refused)?;
        let mut rows = lock(&self.rows.store);
        if old.as_ref() != Some(&new) {
            if rows.get(&new).is_some() {
                return Err(self.duplicate());
            }
            if let Some(old) = old {
                rows.delete(&old);
            }
        }
        rows.put(new, val);
        Ok(())
    }
}

/// A scan over one table.
#[repr(C)]
pub struct ExpanseCursor<S: Store> {
    /// SQLite's base object. Must be first.
    base: sqlite3_vtab_cursor,
    rows: Rows<S>,
    lo: Bound<S::Key>,
    hi: Bound<S::Key>,
    desc: bool,
    /// The current row; `None` at EOF.
    row: Option<(S::Key, S::Val)>,
}

fn as_ref_bound<K>(b: &Bound<K>) -> Bound<&K> {
    match b {
        Bound::Unbounded => Bound::Unbounded,
        Bound::Included(k) => Bound::Included(k),
        Bound::Excluded(k) => Bound::Excluded(k),
    }
}

impl<S: Store> ExpanseCursor<S> {
    /// Whether `k` is past the far bound of the scan.
    fn past_end(&self, k: &S::Key) -> bool {
        if self.desc {
            match &self.lo {
                Bound::Unbounded => false,
                Bound::Included(lo) => k < lo,
                Bound::Excluded(lo) => k <= lo,
            }
        } else {
            match &self.hi {
                Bound::Unbounded => false,
                Bound::Included(hi) => k > hi,
                Bound::Excluded(hi) => k >= hi,
            }
        }
    }

    /// Positions on the first row from `from` in scan direction.
    fn seek(&mut self, from: Bound<&S::Key>) {
        let found = {
            let rows = lock(&self.rows.store);
            if self.desc {
                rows.seek_down(from)
            } else {
                rows.seek_up(from)
            }
        };
        self.row = found.filter(|(k, _)| !self.past_end(k));
        if self.row.is_some() {
            self.rows.visited.fetch_add(1, Ordering::Relaxed);
        }
    }
}

// SAFETY: `ExpanseCursor` is `#[repr(C)]` with `sqlite3_vtab_cursor` as its
// first field, which is the layout rusqlite casts the cursor pointer to.
unsafe impl<S: Store> VTabCursor for ExpanseCursor<S> {
    fn filter(&mut self, idx_num: c_int, _idx_str: Option<&str>, args: &Filters<'_>) -> Result<()> {
        let plan = Plan::from_idx_num(idx_num);
        self.desc = plan.desc;
        self.lo = Bound::Unbounded;
        self.hi = Bound::Unbounded;
        let mut next_arg = 0;
        let mut arg = || {
            let v = S::key_for_seek(args[next_arg].get_raw());
            next_arg += 1;
            v
        };
        if plan.eq {
            // A right-hand side the key cannot be (`key = 2.5`) scans
            // everything and leaves the comparison to SQLite.
            if let Some(k) = arg() {
                self.lo = Bound::Included(k.clone());
                self.hi = Bound::Included(k);
            }
        } else {
            if let Some(incl) = plan.lo
                && let Some(k) = arg()
            {
                self.lo = if incl {
                    Bound::Included(k)
                } else {
                    Bound::Excluded(k)
                };
            }
            if let Some(incl) = plan.hi
                && let Some(k) = arg()
            {
                self.hi = if incl {
                    Bound::Included(k)
                } else {
                    Bound::Excluded(k)
                };
            }
        }
        let start = if self.desc {
            self.hi.clone()
        } else {
            self.lo.clone()
        };
        self.seek(as_ref_bound(&start));
        Ok(())
    }

    fn next(&mut self) -> Result<()> {
        if let Some((k, _)) = self.row.take() {
            self.seek(Bound::Excluded(&k));
        }
        Ok(())
    }

    fn eof(&self) -> bool {
        self.row.is_none()
    }

    fn column(&self, ctx: &mut Context, i: c_int) -> Result<()> {
        let Some((k, v)) = &self.row else {
            return Err(fail(
                ffi::SQLITE_MISUSE,
                "column read past the end of the scan",
            ));
        };
        match i {
            0 => ctx.set_result(ToSqlOutput::Borrowed(S::key_to_sql(k))),
            1 => ctx.set_result(ToSqlOutput::Borrowed(S::val_to_sql(v))),
            _ => Err(fail(ffi::SQLITE_RANGE, format!("no column {i}"))),
        }
    }

    fn rowid(&self) -> Result<i64> {
        Err(fail(ffi::SQLITE_MISUSE, "WITHOUT ROWID table has no rowid"))
    }
}
