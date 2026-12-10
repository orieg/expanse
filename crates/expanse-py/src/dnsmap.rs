//! PyO3 wrapper for ExpanseDnsMap (map from DNS wire names to integers, C ABI `expanse_dnsmap_*`).
//!
//! A name is a `bytes` or `bytearray` holding an absolute, uncompressed wire name, its root label
//! included (`b"\x03www\x07example\x03com\x00"`). A `str` is refused: text has no single wire form
//! (escapes, internationalised labels), so the caller converts it.

use expanse_trie::dns::{ExpanseDnsMap as InnerDnsMap, WIRE_NAME_MAX};
use pyo3::exceptions::{PyKeyError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyByteArray, PyByteArrayMethods, PyBytes, PyBytesMethods};
use std::borrow::Cow;

/// Reads a wire-name argument: `bytes` borrowed, `bytearray` copied.
fn extract_wire_name<'a>(name: &'a Bound<'_, PyAny>) -> PyResult<Cow<'a, [u8]>> {
    if let Ok(b) = name.cast::<PyBytes>() {
        return Ok(Cow::Borrowed(b.as_bytes()));
    }
    if let Ok(ba) = name.cast::<PyByteArray>() {
        // SAFETY: the bytes are copied out immediately while the GIL is held, so the bytearray
        // cannot be resized or mutated before the copy completes.
        return Ok(Cow::Owned(unsafe { ba.as_bytes() }.to_vec()));
    }
    Err(PyTypeError::new_err(
        "Expected bytes or bytearray holding a DNS wire name",
    ))
}

// abi-parity: expanse_dnsmap_free
/// A map from domain names, given in wire form, to 64-bit unsigned integers.
///
/// Names are absolute, uncompressed wire names as `bytes`. ASCII letters are folded, so every call
/// ignores case, and names are ordered canonically (RFC 4034 section 6.1). Besides exact lookup the
/// map answers the two ordered questions a name server asks: the closest stored ancestor of a
/// name, and the stored name at or before one.
#[pyclass(unsendable, module = "expanse_trie._expanse")]
pub struct ExpanseDnsMap {
    pub(crate) inner: InnerDnsMap,
}

impl Default for ExpanseDnsMap {
    fn default() -> Self {
        Self::new()
    }
}

#[pymethods]
impl ExpanseDnsMap {
    // abi-parity: expanse_dnsmap_new
    /// Creates an empty DNS name map.
    #[new]
    pub fn new() -> Self {
        Self {
            inner: InnerDnsMap::new(),
        }
    }

    // abi-parity: expanse_dnsmap_len
    /// Number of names stored in the map.
    pub fn __len__(&self) -> usize {
        self.inner.len() as usize
    }

    /// True when the map holds no name.
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Property returning True if empty.
    #[getter]
    pub fn empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Truth value testing for Python.
    pub fn __bool__(&self) -> bool {
        !self.inner.is_empty()
    }

    /// Membership test `name in map`. A byte string that is not a wire name is in no map.
    pub fn __contains__(&self, name: &Bound<'_, PyAny>) -> PyResult<bool> {
        let n = extract_wire_name(name)?;
        Ok(self.inner.get(&n).is_some())
    }

    /// Returns True if `name` is stored.
    pub fn contains(&self, name: &Bound<'_, PyAny>) -> PyResult<bool> {
        self.__contains__(name)
    }

    /// Retrieves `val = map[name]`; raises `KeyError` if the name is missing.
    pub fn __getitem__(&self, name: &Bound<'_, PyAny>) -> PyResult<u64> {
        let n = extract_wire_name(name)?;
        self.inner
            .get(&n)
            .ok_or_else(|| PyKeyError::new_err("Name not found in ExpanseDnsMap"))
    }

    /// Sets `map[name] = val`; raises `ValueError` if `name` is not a wire name.
    pub fn __setitem__(&mut self, name: &Bound<'_, PyAny>, val: u64) -> PyResult<()> {
        self.insert(name, val).map(|_| ())
    }

    /// Deletes `del map[name]`; raises `KeyError` if the name is missing.
    pub fn __delitem__(&mut self, name: &Bound<'_, PyAny>) -> PyResult<()> {
        let n = extract_wire_name(name)?;
        if self.inner.remove(&n).is_some() {
            Ok(())
        } else {
            Err(PyKeyError::new_err("Name not found in ExpanseDnsMap"))
        }
    }

    // abi-parity: expanse_dnsmap_get
    /// Looks up `name`, returning `default` (or None) if absent.
    #[pyo3(signature = (name, default=None))]
    pub fn get(&self, name: &Bound<'_, PyAny>, default: Option<u64>) -> PyResult<Option<u64>> {
        let n = extract_wire_name(name)?;
        Ok(self.inner.get(&n).or(default))
    }

    // abi-parity: expanse_dnsmap_insert
    /// Stores `val` under `name`; returns the previous value, if any.
    ///
    /// Raises `ValueError`, storing nothing, when `name` is not an absolute, uncompressed wire
    /// name: empty or without its root label, a length octet above 63, or longer than 255 octets.
    pub fn insert(&mut self, name: &Bound<'_, PyAny>, val: u64) -> PyResult<Option<u64>> {
        let n = extract_wire_name(name)?;
        self.inner
            .insert(&n, val)
            .map_err(|e| PyValueError::new_err(format!("not a DNS wire name: {e}")))
    }

    // abi-parity: expanse_dnsmap_remove
    /// Removes `name`; returns its value or None if missing.
    pub fn remove(&mut self, name: &Bound<'_, PyAny>) -> PyResult<Option<u64>> {
        let n = extract_wire_name(name)?;
        Ok(self.inner.remove(&n))
    }

    // abi-parity: expanse_dnsmap_closest_encloser
    /// The closest stored ancestor of `name`, the name itself included, as `(offset, value)`.
    ///
    /// `name[offset:]` is the ancestor's wire name, so an offset of 0 is an exact match. None when
    /// no ancestor is stored.
    pub fn closest_encloser(&self, name: &Bound<'_, PyAny>) -> PyResult<Option<(usize, u64)>> {
        let n = extract_wire_name(name)?;
        Ok(self.inner.closest_encloser(&n))
    }

    // abi-parity: expanse_dnsmap_predecessor
    /// Value of the greatest stored name at or before `name` in canonical order, or None.
    pub fn predecessor(&self, name: &Bound<'_, PyAny>) -> PyResult<Option<u64>> {
        let n = extract_wire_name(name)?;
        Ok(self.inner.predecessor(&n))
    }

    // abi-parity: expanse_dnsmap_predecessor_name
    /// The greatest stored name at or before `name` in canonical order, as `(wire_name, value)`.
    ///
    /// The name comes back in lower case, whatever case it was inserted in. None when no stored
    /// name sorts at or before `name`.
    pub fn predecessor_name(
        &self,
        py: Python<'_>,
        name: &Bound<'_, PyAny>,
    ) -> PyResult<Option<(Py<PyAny>, u64)>> {
        let n = extract_wire_name(name)?;
        let mut out = [0u8; WIRE_NAME_MAX];
        Ok(self
            .inner
            .predecessor_name(&n, &mut out)
            .map(|(len, v)| (PyBytes::new(py, &out[..len]).into_any().unbind(), v)))
    }

    // abi-parity: expanse_dnsmap_first_name
    /// The first stored name in canonical order, as `(wire_name, value)`, or None on an empty map.
    ///
    /// With `successor_name` it walks the map holding nothing but the last name seen, so the map
    /// may change between calls.
    pub fn first_name(&self, py: Python<'_>) -> Option<(Py<PyAny>, u64)> {
        let mut out = [0u8; WIRE_NAME_MAX];
        self.inner
            .first_name(&mut out)
            .map(|(len, v)| (PyBytes::new(py, &out[..len]).into_any().unbind(), v))
    }

    // abi-parity: expanse_dnsmap_successor_name
    /// The least stored name strictly after `name` in canonical order, as `(wire_name, value)`.
    ///
    /// `name` need not be stored. The name comes back in lower case. None when no stored name is
    /// after `name`, or when `name` is not a wire name.
    pub fn successor_name(
        &self,
        py: Python<'_>,
        name: &Bound<'_, PyAny>,
    ) -> PyResult<Option<(Py<PyAny>, u64)>> {
        let n = extract_wire_name(name)?;
        let mut out = [0u8; WIRE_NAME_MAX];
        Ok(self
            .inner
            .successor_name(&n, &mut out)
            .map(|(len, v)| (PyBytes::new(py, &out[..len]).into_any().unbind(), v)))
    }

    // abi-parity: expanse_dnsmap_clear
    /// Removes every name and gives the map's memory back; `mem_used()` reads 0 afterwards.
    pub fn clear(&mut self) {
        self.inner.clear();
    }

    // abi-parity: expanse_dnsmap_mem_used
    /// Heap bytes the map's nodes and blocks hold.
    pub fn mem_used(&self) -> usize {
        self.inner.mem_used()
    }

    // abi-parity: expanse_dnsmap_shrink_to_fit
    /// Returns pages that hold nothing live to the system allocator; returns the bytes given back.
    ///
    /// `mem_used()` does not change. Call it after a load or a burst of removals, not per update.
    pub fn shrink_to_fit(&mut self) -> usize {
        self.inner.shrink_to_fit()
    }

    /// Developer representation.
    pub fn __repr__(&self) -> String {
        format!("ExpanseDnsMap(len={})", self.inner.len())
    }
}
