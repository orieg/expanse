//! SQLite virtual table modules backed by Expanse tries (first version).
//!
//! Two modules, registered by [`register`] or by loading the extension:
//!
//! ```sql
//! CREATE VIRTUAL TABLE ids   USING expanse_map;               -- key INTEGER, value INTEGER
//! CREATE VIRTUAL TABLE names USING expanse_strmap(name, gid); -- TEXT key, value of any type
//! ```
//!
//! * `expanse_map` stores `i64 -> i64` in an [`ExpanseMap`](expanse_trie::map::ExpanseMap).
//! * `expanse_strmap` stores a TEXT key (no NUL character) in an
//!   [`ExpanseStrMap`](expanse_trie::strmap::ExpanseStrMap), whose `u64` is a
//!   handle to the SQL value, so the value keeps its storage class.
//!
//! Both support `INSERT`, `UPDATE` (the key included), `DELETE`, point lookups
//! (`key = ?`), key ranges (`>`, `>=`, `<`, `<=`) and scans in key order, with
//! `ORDER BY key [ASC|DESC]` satisfied without a sort. The two optional
//! arguments rename the columns; only the first word of each is read.
//!
//! Limits of this version (docs/DATABASE.md, "SQLite virtual tables"):
//! rows live in memory for the life of the connection; there are no
//! transactions, so `ROLLBACK` does not undo a write; a duplicate key fails
//! the statement and `INSERT OR REPLACE` / `OR IGNORE` are not honoured; a
//! multi-row statement that fails part-way keeps the rows it already wrote.
//!
//! # Seams
//!
//! * [`backend`]: the ordered maps; `ablation-btree-backend` swaps both for
//!   `BTreeMap` under the identical SQL layer.
//! * [`plan`]: xBestIndex as a pure function.
//! * [`store`]: the SQL-value encoding of each table kind.
//! * `table`: the SQLite glue, generic over [`store::Store`].

#[cfg(not(target_pointer_width = "64"))]
compile_error!("expanse-sqlite stores u64 keys in ExpanseMap and needs a 64-bit target");

#[cfg(all(feature = "bundled", feature = "loadable"))]
compile_error!(
    "`loadable` routes every SQLite call through the host's API table and excludes `bundled`: \
     build with --no-default-features --features loadable"
);

pub mod backend;
pub mod plan;
pub mod store;
mod table;

use std::sync::Arc;

use rusqlite::vtab::Module;
use rusqlite::{Connection, Result};

pub use table::{ExpanseCursor, ExpanseVTab, Registry, Table};

#[cfg(not(feature = "ablation-btree-backend"))]
mod backends {
    /// The `expanse_map` backend.
    pub type IntBackend = expanse_trie::map::ExpanseMap;
    /// The `expanse_strmap` backend.
    pub type StrBackend = expanse_trie::strmap::ExpanseStrMap;
    /// Reported by [`crate::BACKEND`].
    pub const NAME: &str = "expanse";
}

#[cfg(feature = "ablation-btree-backend")]
mod backends {
    /// The `expanse_map` backend (ablation).
    pub type IntBackend = std::collections::BTreeMap<u64, u64>;
    /// The `expanse_strmap` backend (ablation).
    pub type StrBackend = std::collections::BTreeMap<Vec<u8>, u64>;
    /// Reported by [`crate::BACKEND`].
    pub const NAME: &str = "btree";
}

/// The store behind `expanse_map` in this build.
pub type IntTable = store::IntStore<backends::IntBackend>;
/// The store behind `expanse_strmap` in this build.
pub type StrTable = store::StrStore<backends::StrBackend>;

/// Which backend this build registers: `"expanse"`, or `"btree"` under the
/// `ablation-btree-backend` feature. Also returned by the SQL function
/// `expanse_sqlite_backend()`, so a loaded extension can be identified.
pub const BACKEND: &str = backends::NAME;

/// The registries [`register`] created: the rows of every table each module
/// creates on that connection.
pub struct Registries {
    /// `expanse_map` tables.
    pub map: Arc<Registry<IntTable>>,
    /// `expanse_strmap` tables.
    pub strmap: Arc<Registry<StrTable>>,
}

impl Registries {
    /// Rows the scans of `schema.table` have returned, whichever module made
    /// it; `None` when neither did.
    #[must_use]
    pub fn rows_visited(&self, schema: &str, table: &str) -> Option<u64> {
        self.map
            .rows_visited(schema, table)
            .or_else(|| self.strmap.rows_visited(schema, table))
    }
}

/// Registers `expanse_map` and `expanse_strmap` on `conn`.
///
/// Each registration owns the rows of the tables created through it, so
/// registering again on the same connection replaces the modules and the
/// tables created afterwards start a new registry.
pub fn register(conn: &Connection) -> Result<Registries> {
    // Constants, so `&MAP_MODULE` is promoted to a `'static` borrow: a
    // `static` would have to be `Sync`, which the raw pointers in SQLite's
    // vtab struct are not.
    const MAP_MODULE: Module<'static, ExpanseVTab<IntTable>> =
        Module::update_module().without_rowid();
    const STRMAP_MODULE: Module<'static, ExpanseVTab<StrTable>> =
        Module::update_module().without_rowid();
    let regs = Registries {
        map: Arc::new(Registry::default()),
        strmap: Arc::new(Registry::default()),
    };
    conn.create_module(c"expanse_map", &MAP_MODULE, Some(Arc::clone(&regs.map)))?;
    conn.create_module(
        c"expanse_strmap",
        &STRMAP_MODULE,
        Some(Arc::clone(&regs.strmap)),
    )?;
    Ok(regs)
}

/// The loadable-extension entry point SQLite looks for when no other name is
/// given (`.load ./libexpanse_sqlite`).
///
/// # Safety
///
/// Called by SQLite with a valid connection, error-message out-pointer and API
/// table, as `sqlite3_load_extension` does.
#[cfg(feature = "loadable")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sqlite3_extension_init(
    db: *mut rusqlite::ffi::sqlite3,
    pz_err_msg: *mut *mut std::ffi::c_char,
    p_api: *mut rusqlite::ffi::sqlite3_api_routines,
) -> std::ffi::c_int {
    // SAFETY: the arguments are SQLite's, forwarded unchanged; `init` only
    // registers modules and a function, as `extension_init2` requires.
    unsafe { Connection::extension_init2(db, pz_err_msg, p_api, init) }
}

/// The entry point SQLite derives from the file name `libexpanse_sqlite.*`
/// (`sqlite3_` + the name's letters + `_init`).
///
/// # Safety
///
/// As [`sqlite3_extension_init`].
#[cfg(feature = "loadable")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sqlite3_expansesqlite_init(
    db: *mut rusqlite::ffi::sqlite3,
    pz_err_msg: *mut *mut std::ffi::c_char,
    p_api: *mut rusqlite::ffi::sqlite3_api_routines,
) -> std::ffi::c_int {
    // SAFETY: as in `sqlite3_extension_init`.
    unsafe { Connection::extension_init2(db, pz_err_msg, p_api, init) }
}

#[cfg(feature = "loadable")]
fn init(db: Connection) -> Result<bool> {
    register_all(&db)?;
    Ok(false)
}

/// [`register`], plus two SQL functions:
///
/// * `expanse_sqlite_backend()`: [`BACKEND`], so a loaded build identifies
///   itself;
/// * `expanse_sqlite_rows_visited(table [, schema])`: the rows the scans of
///   an `expanse_map` or `expanse_strmap` table have positioned on since it
///   was created (`schema` defaults to `main`), or NULL for any other table.
///   SQLite re-checks every constraint a scan uses, so a scan wider than its
///   plan returns the right rows and shows only in this count.
pub fn register_all(conn: &Connection) -> Result<()> {
    use rusqlite::functions::FunctionFlags;
    let regs = register(conn)?;
    conn.create_scalar_function(
        c"expanse_sqlite_backend",
        0,
        FunctionFlags::SQLITE_DETERMINISTIC | FunctionFlags::SQLITE_UTF8,
        |_| Ok(BACKEND),
    )?;
    for n_arg in [1, 2] {
        let regs = Registries {
            map: Arc::clone(&regs.map),
            strmap: Arc::clone(&regs.strmap),
        };
        conn.create_scalar_function(
            c"expanse_sqlite_rows_visited",
            n_arg,
            FunctionFlags::SQLITE_UTF8,
            move |ctx| {
                let table: String = ctx.get(0)?;
                let schema: String = if ctx.len() > 1 {
                    ctx.get(1)?
                } else {
                    "main".to_owned()
                };
                Ok(regs.rows_visited(&schema, &table).map(|n| n as i64))
            },
        )?;
    }
    Ok(())
}
