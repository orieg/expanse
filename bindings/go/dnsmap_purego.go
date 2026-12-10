//go:build !cgo || expanse_purego

package expanse

import "runtime"

// DnsMap is a canonical-ordered map from uncompressed DNS wire names to uint64
// values, backed by ExpanseDnsMap (expanse_dnsmap_*).
//
// Names are absolute, uncompressed wire names (RFC 1035 §3.1) ending at the
// zero-length root label. ASCII letters are folded so lookups ignore case, and
// names are ordered canonically (RFC 4034 §6.1).
type DnsMap struct {
	ptr uintptr
}

// NewDnsMap returns an empty DNS wire-name map. Call Free when done, or let
// the finalizer release the native handle.
func NewDnsMap() *DnsMap {
	ensureLoaded()
	m := &DnsMap{
		ptr: expanse_dnsmap_new(),
	}
	runtime.SetFinalizer(m, (*DnsMap).Free)
	return m
}

// Set stores value under name, replacing any previous value. Returns an error
// wrapping ErrDnsWireName without modifying the map if name is not a wire name.
func (m *DnsMap) Set(name []byte, value uint64) error {
	_, _, err := m.Insert(name, value)
	return err
}

// Insert stores value under name. When replaced is true, oldValue holds the
// previous value; when name is not a valid wire name, err wraps ErrDnsWireName
// and the map is unchanged.
func (m *DnsMap) Insert(name []byte, value uint64) (oldValue uint64, replaced bool, err error) {
	defer runtime.KeepAlive(m)
	defer runtime.KeepAlive(name)
	var old uint64
	status := expanse_dnsmap_insert(m.ptr, dnsNamePtr(name), uintptr(len(name)), value, &old)
	if status == dnsInsertReplaced {
		return old, true, nil
	}
	if status == dnsInsertInserted {
		return 0, false, nil
	}
	return 0, false, dnsInsertStatusErr(status)
}

// Get returns the value stored under name and whether it is present. Non-wire
// byte slices are treated as absent.
func (m *DnsMap) Get(name []byte) (uint64, bool) {
	defer runtime.KeepAlive(m)
	defer runtime.KeepAlive(name)
	var val uint64
	if expanse_dnsmap_get(m.ptr, dnsNamePtr(name), uintptr(len(name)), &val) {
		return val, true
	}
	return 0, false
}

// Contains reports whether name is stored in the map.
func (m *DnsMap) Contains(name []byte) bool {
	defer runtime.KeepAlive(m)
	defer runtime.KeepAlive(name)
	return expanse_dnsmap_get(m.ptr, dnsNamePtr(name), uintptr(len(name)), nil)
}

// Remove deletes name, returning its previous value and whether it was present.
func (m *DnsMap) Remove(name []byte) (uint64, bool) {
	defer runtime.KeepAlive(m)
	defer runtime.KeepAlive(name)
	var old uint64
	if expanse_dnsmap_remove(m.ptr, dnsNamePtr(name), uintptr(len(name)), &old) {
		return old, true
	}
	return 0, false
}

// Delete removes name and reports whether it was present.
func (m *DnsMap) Delete(name []byte) bool {
	defer runtime.KeepAlive(m)
	defer runtime.KeepAlive(name)
	return expanse_dnsmap_remove(m.ptr, dnsNamePtr(name), uintptr(len(name)), nil)
}

// Size returns the number of stored names.
func (m *DnsMap) Size() uint64 {
	defer runtime.KeepAlive(m)
	return expanse_dnsmap_len(m.ptr)
}

// MemoryUsed returns the native heap bytes held by the map's nodes and blocks.
func (m *DnsMap) MemoryUsed() uint64 {
	defer runtime.KeepAlive(m)
	return uint64(expanse_dnsmap_mem_used(m.ptr))
}

// ShrinkToFit releases pages holding nothing live to the allocator and reports
// the bytes released. MemoryUsed is unchanged.
func (m *DnsMap) ShrinkToFit() uint64 {
	defer runtime.KeepAlive(m)
	return uint64(expanse_dnsmap_shrink_to_fit(m.ptr))
}

// ClosestEncloser finds the closest stored ancestor of name (including name
// itself). On ok == true, name[offset:] is the ancestor's wire name (0 is an
// exact match) and value is its stored value.
func (m *DnsMap) ClosestEncloser(name []byte) (offset int, value uint64, ok bool) {
	defer runtime.KeepAlive(m)
	defer runtime.KeepAlive(name)
	var off uintptr
	var val uint64
	if expanse_dnsmap_closest_encloser(m.ptr, dnsNamePtr(name), uintptr(len(name)), &off, &val) {
		return int(off), val, true
	}
	return 0, 0, false
}

// Predecessor returns the value of the greatest stored name at or before name
// in canonical order, and whether one exists.
func (m *DnsMap) Predecessor(name []byte) (uint64, bool) {
	defer runtime.KeepAlive(m)
	defer runtime.KeepAlive(name)
	var val uint64
	if expanse_dnsmap_predecessor(m.ptr, dnsNamePtr(name), uintptr(len(name)), &val) {
		return val, true
	}
	return 0, false
}

// PredecessorName returns the greatest stored name at or before name in
// canonical order (as a fresh lower-cased wire-name slice), its value, and
// whether one exists.
func (m *DnsMap) PredecessorName(name []byte) ([]byte, uint64, bool) {
	defer runtime.KeepAlive(m)
	defer runtime.KeepAlive(name)
	var buf [WireNameMax]byte
	var nameLen uintptr
	var val uint64
	if !expanse_dnsmap_predecessor_name(
		m.ptr,
		dnsNamePtr(name),
		uintptr(len(name)),
		&buf[0],
		&nameLen,
		&val,
	) {
		return nil, 0, false
	}
	out := make([]byte, int(nameLen))
	copy(out, buf[:int(nameLen)])
	runtime.KeepAlive(&buf)
	return out, val, true
}

// FirstName returns the first stored name in canonical order (as a fresh
// lower-cased wire-name slice), its value, and whether the map holds any name.
// With SuccessorName it walks the map holding nothing but the last name seen,
// so the map may change between calls.
func (m *DnsMap) FirstName() ([]byte, uint64, bool) {
	defer runtime.KeepAlive(m)
	var buf [WireNameMax]byte
	var nameLen uintptr
	var val uint64
	if !expanse_dnsmap_first_name(m.ptr, &buf[0], &nameLen, &val) {
		return nil, 0, false
	}
	out := make([]byte, int(nameLen))
	copy(out, buf[:int(nameLen)])
	runtime.KeepAlive(&buf)
	return out, val, true
}

// SuccessorName returns the least stored name strictly after name in
// canonical order (as a fresh lower-cased wire-name slice), its value, and
// whether one exists. name need not be stored; a slice that is not a wire
// name has no successor.
func (m *DnsMap) SuccessorName(name []byte) ([]byte, uint64, bool) {
	defer runtime.KeepAlive(m)
	defer runtime.KeepAlive(name)
	var buf [WireNameMax]byte
	var nameLen uintptr
	var val uint64
	if !expanse_dnsmap_successor_name(
		m.ptr,
		dnsNamePtr(name),
		uintptr(len(name)),
		&buf[0],
		&nameLen,
		&val,
	) {
		return nil, 0, false
	}
	out := make([]byte, int(nameLen))
	copy(out, buf[:int(nameLen)])
	runtime.KeepAlive(&buf)
	return out, val, true
}

// Clear removes every name and returns the map's memory; MemoryUsed reads 0
// afterwards and the map takes inserts as a new one does.
func (m *DnsMap) Clear() {
	defer runtime.KeepAlive(m)
	expanse_dnsmap_clear(m.ptr)
}

// Free releases the native handle. Idempotent.
func (m *DnsMap) Free() {
	runtime.SetFinalizer(m, nil)
	if m.ptr != 0 {
		expanse_dnsmap_free(m.ptr)
		m.ptr = 0
	}
}
