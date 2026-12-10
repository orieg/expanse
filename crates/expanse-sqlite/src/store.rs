//! The two table kinds: how SQL values map onto a backend's keys and values.
//!
//! * [`IntStore`] (`expanse_map`): `key INTEGER`, `value INTEGER`. The signed
//!   SQL key is stored as `key ^ (1 << 63)`, which maps `i64` order onto `u64`
//!   order, so an ascending trie walk is an ascending SQL scan, negative keys
//!   included. The value is stored as its two's-complement bits.
//! * [`StrStore`] (`expanse_strmap`): `key TEXT`, `value` of any type. The key
//!   is the text's bytes, whose byte order is SQLite's `BINARY` collation
//!   order. The trie's `u64` is a handle into a slab of SQL values
//!   ([`ValueSlab`]), so the value column keeps its storage class: INTEGER,
//!   REAL, TEXT, BLOB or NULL.

use std::ops::Bound;

use rusqlite::types::{Value, ValueRef};

use crate::backend::{BytesBackend, U64Backend};

/// Why a SQL value was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The key is NULL.
    NullKey,
    /// The value's storage class is not one this column holds.
    Mismatch(&'static str),
}

/// A table kind: the SQL layer in `table.rs` is generic over it.
pub trait Store: Send + 'static {
    /// A decoded key, in the backend's order.
    type Key: Clone + Ord + std::fmt::Debug + Send;
    /// A decoded value.
    type Val: Clone + Send;

    /// The declared type of the key column.
    const KEY_TYPE: &'static str;
    /// The declared type of the value column (empty: no affinity).
    const VALUE_TYPE: &'static str;

    /// An empty store.
    fn empty() -> Self;
    /// Number of rows.
    fn len(&self) -> u64;
    /// Whether the store holds no row.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A key for a write: refuses what the column cannot store.
    fn key_for_write(v: ValueRef<'_>) -> Result<Self::Key, Refusal>;
    /// A value for a write: refuses what the column cannot store.
    fn val_for_write(v: ValueRef<'_>) -> Result<Self::Val, Refusal>;
    /// A key for a scan bound or a lookup, or `None` when `v` is not of the
    /// key's storage class. `None` means "no bound": the caller scans a
    /// superset and SQLite, which re-checks every constraint, filters it.
    fn key_for_seek(v: ValueRef<'_>) -> Option<Self::Key>;

    /// The key as SQL.
    fn key_to_sql(k: &Self::Key) -> ValueRef<'_>;
    /// The value as SQL.
    fn val_to_sql(v: &Self::Val) -> ValueRef<'_>;

    /// The value at `k`.
    fn get(&self, k: &Self::Key) -> Option<Self::Val>;
    /// Inserts or overwrites.
    fn put(&mut self, k: Self::Key, v: Self::Val);
    /// Removes `k`; whether it was present.
    fn delete(&mut self, k: &Self::Key) -> bool;
    /// The first row at or after `from`.
    fn seek_up(&self, from: Bound<&Self::Key>) -> Option<(Self::Key, Self::Val)>;
    /// The last row at or before `from`.
    fn seek_down(&self, from: Bound<&Self::Key>) -> Option<(Self::Key, Self::Val)>;
}

const SIGN: u64 = 1 << 63;

/// `expanse_map`: `i64 -> i64` over a [`U64Backend`].
pub struct IntStore<B: U64Backend> {
    map: B,
}

impl<B: U64Backend> IntStore<B> {
    fn enc(k: i64) -> u64 {
        (k as u64) ^ SIGN
    }
    fn dec(k: u64) -> i64 {
        (k ^ SIGN) as i64
    }
}

fn map_bound(b: Bound<&i64>, f: impl Fn(i64) -> u64) -> Bound<u64> {
    match b {
        Bound::Unbounded => Bound::Unbounded,
        Bound::Included(k) => Bound::Included(f(*k)),
        Bound::Excluded(k) => Bound::Excluded(f(*k)),
    }
}

impl<B: U64Backend> Store for IntStore<B> {
    type Key = i64;
    type Val = i64;
    const KEY_TYPE: &'static str = "INTEGER";
    const VALUE_TYPE: &'static str = "INTEGER";

    fn empty() -> Self {
        IntStore { map: B::empty() }
    }
    fn len(&self) -> u64 {
        self.map.len()
    }
    fn key_for_write(v: ValueRef<'_>) -> Result<i64, Refusal> {
        match v {
            ValueRef::Integer(k) => Ok(k),
            ValueRef::Null => Err(Refusal::NullKey),
            _ => Err(Refusal::Mismatch("expanse_map keys must be INTEGER")),
        }
    }
    fn val_for_write(v: ValueRef<'_>) -> Result<i64, Refusal> {
        match v {
            ValueRef::Integer(x) => Ok(x),
            _ => Err(Refusal::Mismatch("expanse_map values must be INTEGER")),
        }
    }
    fn key_for_seek(v: ValueRef<'_>) -> Option<i64> {
        match v {
            ValueRef::Integer(k) => Some(k),
            _ => None,
        }
    }
    fn key_to_sql(k: &i64) -> ValueRef<'_> {
        ValueRef::Integer(*k)
    }
    fn val_to_sql(v: &i64) -> ValueRef<'_> {
        ValueRef::Integer(*v)
    }
    fn get(&self, k: &i64) -> Option<i64> {
        self.map.get(Self::enc(*k)).map(|v| v as i64)
    }
    fn put(&mut self, k: i64, v: i64) {
        self.map.insert(Self::enc(k), v as u64);
    }
    fn delete(&mut self, k: &i64) -> bool {
        self.map.remove(Self::enc(*k)).is_some()
    }
    fn seek_up(&self, from: Bound<&i64>) -> Option<(i64, i64)> {
        self.map
            .seek_up(map_bound(from, Self::enc))
            .map(|(k, v)| (Self::dec(k), v as i64))
    }
    fn seek_down(&self, from: Bound<&i64>) -> Option<(i64, i64)> {
        self.map
            .seek_down(map_bound(from, Self::enc))
            .map(|(k, v)| (Self::dec(k), v as i64))
    }
}

/// SQL values addressed by a `u64` handle, with a free list.
///
/// The trie stores only the handle; the slab owns the value. A replacement
/// for a value encoding that inlines small integers into the trie's own word
/// belongs here.
#[derive(Default)]
pub struct ValueSlab {
    slots: Vec<Value>,
    free: Vec<u64>,
}

impl ValueSlab {
    /// Stores `v`; returns its handle.
    pub fn alloc(&mut self, v: Value) -> u64 {
        if let Some(h) = self.free.pop() {
            self.slots[h as usize] = v;
            h
        } else {
            self.slots.push(v);
            (self.slots.len() - 1) as u64
        }
    }
    /// The value at `h`.
    #[must_use]
    pub fn get(&self, h: u64) -> &Value {
        &self.slots[h as usize]
    }
    /// Overwrites the value at `h`.
    pub fn set(&mut self, h: u64, v: Value) {
        self.slots[h as usize] = v;
    }
    /// Releases `h`, dropping its value.
    pub fn release(&mut self, h: u64) {
        self.slots[h as usize] = Value::Null;
        self.free.push(h);
    }
    /// Handles in use.
    #[must_use]
    pub fn live(&self) -> usize {
        self.slots.len() - self.free.len()
    }
}

/// `expanse_strmap`: TEXT key -> any SQL value, over a [`BytesBackend`].
pub struct StrStore<B: BytesBackend> {
    map: B,
    values: ValueSlab,
}

impl<B: BytesBackend> StrStore<B> {
    /// Values held, which must equal the row count: a leak or a double free
    /// in the slab shows here.
    #[must_use]
    pub fn live_values(&self) -> usize {
        self.values.live()
    }
}

fn bytes_bound(b: Bound<&Vec<u8>>) -> Bound<&[u8]> {
    match b {
        Bound::Unbounded => Bound::Unbounded,
        Bound::Included(k) => Bound::Included(k.as_slice()),
        Bound::Excluded(k) => Bound::Excluded(k.as_slice()),
    }
}

impl<B: BytesBackend> Store for StrStore<B> {
    type Key = Vec<u8>;
    type Val = Value;
    const KEY_TYPE: &'static str = "TEXT";
    const VALUE_TYPE: &'static str = "";

    fn empty() -> Self {
        StrStore {
            map: B::empty(),
            values: ValueSlab::default(),
        }
    }
    fn len(&self) -> u64 {
        self.map.len()
    }
    fn key_for_write(v: ValueRef<'_>) -> Result<Vec<u8>, Refusal> {
        match v {
            ValueRef::Text(t) if t.contains(&0) => Err(Refusal::Mismatch(
                "expanse_strmap keys must not contain a NUL character",
            )),
            ValueRef::Text(t) => Ok(t.to_vec()),
            ValueRef::Null => Err(Refusal::NullKey),
            _ => Err(Refusal::Mismatch("expanse_strmap keys must be TEXT")),
        }
    }
    fn val_for_write(v: ValueRef<'_>) -> Result<Value, Refusal> {
        Value::try_from(v)
            .map_err(|_| Refusal::Mismatch("expanse_strmap TEXT values must be valid UTF-8"))
    }
    fn key_for_seek(v: ValueRef<'_>) -> Option<Vec<u8>> {
        match v {
            // A bound holding a NUL is valid; the backend maps it onto the
            // NUL-free keys (`backend::up_bound`). A lookup of one finds
            // nothing, as no stored key holds a NUL.
            ValueRef::Text(t) => Some(t.to_vec()),
            _ => None,
        }
    }
    fn key_to_sql(k: &Vec<u8>) -> ValueRef<'_> {
        ValueRef::Text(k)
    }
    fn val_to_sql(v: &Value) -> ValueRef<'_> {
        v.into()
    }
    fn get(&self, k: &Vec<u8>) -> Option<Value> {
        self.map.get(k).map(|h| self.values.get(h).clone())
    }
    fn put(&mut self, k: Vec<u8>, v: Value) {
        match self.map.get(&k) {
            Some(h) => self.values.set(h, v),
            None => {
                let h = self.values.alloc(v);
                self.map.insert(&k, h);
            }
        }
    }
    fn delete(&mut self, k: &Vec<u8>) -> bool {
        match self.map.remove(k) {
            Some(h) => {
                self.values.release(h);
                true
            }
            None => false,
        }
    }
    fn seek_up(&self, from: Bound<&Vec<u8>>) -> Option<(Vec<u8>, Value)> {
        self.map
            .seek_up(bytes_bound(from))
            .map(|(k, h)| (k, self.values.get(h).clone()))
    }
    fn seek_down(&self, from: Bound<&Vec<u8>>) -> Option<(Vec<u8>, Value)> {
        self.map
            .seek_down(bytes_bound(from))
            .map(|(k, h)| (k, self.values.get(h).clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use expanse_trie::map::ExpanseMap;
    use expanse_trie::strmap::ExpanseStrMap;

    #[test]
    fn int_keys_scan_in_signed_order() {
        let mut s = IntStore::<ExpanseMap>::empty();
        let keys = [i64::MIN, -5, -1, 0, 1, 7, i64::MAX];
        for (i, &k) in keys.iter().rev().enumerate() {
            s.put(k, i as i64);
        }
        let mut seen = Vec::new();
        let mut at = s.seek_up(Bound::Unbounded);
        while let Some((k, _)) = at {
            seen.push(k);
            at = s.seek_up(Bound::Excluded(&k));
        }
        assert_eq!(seen, keys);
        assert_eq!(s.seek_down(Bound::Excluded(&0)), Some((-1, 4)));
        assert_eq!(s.get(&i64::MIN), Some(6));
    }

    #[test]
    fn str_store_recycles_value_handles() {
        let mut s = StrStore::<ExpanseStrMap>::empty();
        for i in 0..100 {
            s.put(format!("k{i}").into_bytes(), Value::Integer(i));
        }
        for i in 0..50 {
            assert!(s.delete(&format!("k{i}").into_bytes()));
        }
        assert!(!s.delete(&b"k0".to_vec()));
        for i in 0..50 {
            s.put(format!("n{i}").into_bytes(), Value::Blob(vec![i as u8]));
        }
        // Overwriting keeps the handle.
        s.put(b"n1".to_vec(), Value::Text("t".into()));
        assert_eq!(s.len(), 100);
        assert_eq!(s.live_values(), 100);
        assert_eq!(s.values.slots.len(), 100, "freed handles were not reused");
        assert_eq!(s.get(&b"n1".to_vec()), Some(Value::Text("t".into())));
    }

    #[test]
    fn writes_refuse_what_the_column_cannot_hold() {
        type I = IntStore<ExpanseMap>;
        type S = StrStore<ExpanseStrMap>;
        assert_eq!(I::key_for_write(ValueRef::Null), Err(Refusal::NullKey));
        assert!(matches!(
            I::key_for_write(ValueRef::Real(1.0)),
            Err(Refusal::Mismatch(_))
        ));
        assert!(matches!(
            I::val_for_write(ValueRef::Null),
            Err(Refusal::Mismatch(_))
        ));
        assert!(matches!(
            S::key_for_write(ValueRef::Text(b"a\0b")),
            Err(Refusal::Mismatch(_))
        ));
        assert!(matches!(
            S::key_for_write(ValueRef::Integer(3)),
            Err(Refusal::Mismatch(_))
        ));
        assert_eq!(S::val_for_write(ValueRef::Null), Ok(Value::Null));
        assert_eq!(I::key_for_seek(ValueRef::Real(2.5)), None);
        assert_eq!(S::key_for_seek(ValueRef::Integer(2)), None);
    }
}
