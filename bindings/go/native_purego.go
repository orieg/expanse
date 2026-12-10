//go:build !cgo || expanse_purego

package expanse

import (
	"unsafe"

	"github.com/ebitengine/purego"
)

// Identity
var expanse_version func() string

// Set
var (
	expanse_set_new               func() uintptr
	expanse_set_free              func(set uintptr)
	expanse_set_insert            func(set uintptr, key uint64) bool
	expanse_set_remove            func(set uintptr, key uint64) bool
	expanse_set_contains          func(set uintptr, key uint64) bool
	expanse_set_len               func(set uintptr) uint64
	expanse_set_mem_used          func(set uintptr) uintptr
	expanse_set_mem_held          func(set uintptr) uintptr
	expanse_set_shrink_to_fit     func(set uintptr) uintptr
	expanse_set_clear             func(set uintptr)
	expanse_set_first             func(set uintptr, keyOut *uint64) bool
	expanse_set_last              func(set uintptr, keyOut *uint64) bool
	expanse_set_next_at_or_after  func(set uintptr, key uint64, keyOut *uint64) bool
	expanse_set_next_after        func(set uintptr, key uint64, keyOut *uint64) bool
	expanse_set_prev_at_or_before func(set uintptr, key uint64, keyOut *uint64) bool
	expanse_set_prev_before       func(set uintptr, key uint64, keyOut *uint64) bool
	expanse_set_count_below       func(set uintptr, key uint64) uint64
	expanse_set_count_range       func(set uintptr, lo, hi uint64) uint64
	expanse_set_by_count          func(set uintptr, n uint64, keyOut *uint64) bool
	expanse_set_contains_batch    func(set uintptr, keys *uint64, outPresent *bool, count uintptr) uintptr
	expanse_set_validate          func(set uintptr) bool
)

// Map
var (
	expanse_map_new               func() uintptr
	expanse_map_free              func(mapPtr uintptr)
	expanse_map_insert            func(mapPtr uintptr, key, value uint64, oldOut *uint64) bool
	expanse_map_get               func(mapPtr uintptr, key uint64, valueOut *uint64) bool
	expanse_map_contains          func(mapPtr uintptr, key uint64) bool
	expanse_map_get_batch         func(mapPtr uintptr, keys *uint64, outValues *uint64, outFound *bool, count uintptr) uintptr
	expanse_map_remove            func(mapPtr uintptr, key uint64, oldOut *uint64) bool
	expanse_map_len               func(mapPtr uintptr) uint64
	expanse_map_mem_used          func(mapPtr uintptr) uintptr
	expanse_map_mem_held          func(mapPtr uintptr) uintptr
	expanse_map_shrink_to_fit     func(mapPtr uintptr) uintptr
	expanse_map_clear             func(mapPtr uintptr)
	expanse_map_validate          func(mapPtr uintptr) bool
	expanse_map_validate_explain  func(mapPtr uintptr, buf unsafe.Pointer, bufLen uintptr) bool
	expanse_map_slot              func(mapPtr uintptr, key uint64) *uint64
	expanse_map_ins_slot          func(mapPtr uintptr, key uint64) *uint64
	expanse_map_first             func(mapPtr uintptr, keyOut, valueOut *uint64) bool
	expanse_map_last              func(mapPtr uintptr, keyOut, valueOut *uint64) bool
	expanse_map_next_at_or_after  func(mapPtr uintptr, key uint64, keyOut, valueOut *uint64) bool
	expanse_map_next_after        func(mapPtr uintptr, key uint64, keyOut, valueOut *uint64) bool
	expanse_map_prev_at_or_before func(mapPtr uintptr, key uint64, keyOut, valueOut *uint64) bool
	expanse_map_prev_before       func(mapPtr uintptr, key uint64, keyOut, valueOut *uint64) bool
	expanse_map_count_below       func(mapPtr uintptr, key uint64) uint64
	expanse_map_count_range       func(mapPtr uintptr, lo, hi uint64) uint64
	expanse_map_by_count          func(mapPtr uintptr, n uint64, keyOut, valueOut *uint64) bool
)

// BytesMap
var (
	expanse_bytesmap_new      func() uintptr
	expanse_bytesmap_free     func(mapPtr uintptr)
	expanse_bytesmap_insert   func(mapPtr uintptr, key unsafe.Pointer, len uintptr, value uint64, oldOut *uint64) bool
	expanse_bytesmap_get      func(mapPtr uintptr, key unsafe.Pointer, len uintptr, valueOut *uint64) bool
	expanse_bytesmap_contains func(mapPtr uintptr, key unsafe.Pointer, len uintptr) bool
	expanse_bytesmap_remove   func(mapPtr uintptr, key unsafe.Pointer, len uintptr, oldOut *uint64) bool
	expanse_bytesmap_slot     func(mapPtr uintptr, key unsafe.Pointer, len uintptr) *uint64
	expanse_bytesmap_ins_slot func(mapPtr uintptr, key unsafe.Pointer, len uintptr) *uint64
	expanse_bytesmap_len      func(mapPtr uintptr) uint64
	expanse_bytesmap_mem_used func(mapPtr uintptr) uintptr
	expanse_bytesmap_clear    func(mapPtr uintptr)
	expanse_bytesmap_for_each func(mapPtr uintptr, cb uintptr, userCtx unsafe.Pointer) uintptr
)

// OrderedBytesMap
var (
	expanse_ordered_bytesmap_new               func() uintptr
	expanse_ordered_bytesmap_free              func(mapPtr uintptr)
	expanse_ordered_bytesmap_insert            func(mapPtr uintptr, key unsafe.Pointer, len uintptr, value uint64, oldOut *uint64) bool
	expanse_ordered_bytesmap_get               func(mapPtr uintptr, key unsafe.Pointer, len uintptr, valueOut *uint64) bool
	expanse_ordered_bytesmap_contains          func(mapPtr uintptr, key unsafe.Pointer, len uintptr) bool
	expanse_ordered_bytesmap_remove            func(mapPtr uintptr, key unsafe.Pointer, len uintptr, oldOut *uint64) bool
	expanse_ordered_bytesmap_slot              func(mapPtr uintptr, key unsafe.Pointer, len uintptr) *uint64
	expanse_ordered_bytesmap_ins_slot          func(mapPtr uintptr, key unsafe.Pointer, len uintptr) *uint64
	expanse_ordered_bytesmap_len               func(mapPtr uintptr) uint64
	expanse_ordered_bytesmap_mem_used          func(mapPtr uintptr) uintptr
	expanse_ordered_bytesmap_mem_held          func(mapPtr uintptr) uintptr
	expanse_ordered_bytesmap_shrink_to_fit     func(mapPtr uintptr) uintptr
	expanse_ordered_bytesmap_clear             func(mapPtr uintptr)
	expanse_ordered_bytesmap_first             func(mapPtr uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_ordered_bytesmap_last              func(mapPtr uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_ordered_bytesmap_next_at_or_after  func(mapPtr uintptr, key unsafe.Pointer, len uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_ordered_bytesmap_next_after        func(mapPtr uintptr, key unsafe.Pointer, len uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_ordered_bytesmap_prev_at_or_before func(mapPtr uintptr, key unsafe.Pointer, len uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_ordered_bytesmap_prev_before       func(mapPtr uintptr, key unsafe.Pointer, len uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
)

// DnsMap
var (
	expanse_dnsmap_new              func() uintptr
	expanse_dnsmap_free             func(mapPtr uintptr)
	expanse_dnsmap_insert           func(mapPtr uintptr, name unsafe.Pointer, len uintptr, value uint64, oldOut *uint64) int32
	expanse_dnsmap_get              func(mapPtr uintptr, name unsafe.Pointer, len uintptr, valueOut *uint64) bool
	expanse_dnsmap_remove           func(mapPtr uintptr, name unsafe.Pointer, len uintptr, oldOut *uint64) bool
	expanse_dnsmap_len              func(mapPtr uintptr) uint64
	expanse_dnsmap_mem_used         func(mapPtr uintptr) uintptr
	expanse_dnsmap_shrink_to_fit    func(mapPtr uintptr) uintptr
	expanse_dnsmap_closest_encloser func(mapPtr uintptr, name unsafe.Pointer, len uintptr, offsetOut *uintptr, valueOut *uint64) bool
	expanse_dnsmap_predecessor      func(mapPtr uintptr, name unsafe.Pointer, len uintptr, valueOut *uint64) bool
	expanse_dnsmap_predecessor_name func(mapPtr uintptr, name unsafe.Pointer, len uintptr, nameOut *uint8, nameLenOut *uintptr, valueOut *uint64) bool
	expanse_dnsmap_clear            func(mapPtr uintptr)
	expanse_dnsmap_first_name       func(mapPtr uintptr, nameOut *uint8, nameLenOut *uintptr, valueOut *uint64) bool
	expanse_dnsmap_successor_name   func(mapPtr uintptr, name unsafe.Pointer, len uintptr, nameOut *uint8, nameLenOut *uintptr, valueOut *uint64) bool
)

// StrMap
var (
	expanse_strmap_new                  func() uintptr
	expanse_strmap_free                 func(mapPtr uintptr)
	expanse_strmap_insert               func(mapPtr uintptr, key unsafe.Pointer, value uint64, oldOut *uint64) bool
	expanse_strmap_get                  func(mapPtr uintptr, key unsafe.Pointer, valueOut *uint64) bool
	expanse_strmap_contains             func(mapPtr uintptr, key unsafe.Pointer) bool
	expanse_strmap_remove               func(mapPtr uintptr, key unsafe.Pointer, oldOut *uint64) bool
	expanse_strmap_slot                 func(mapPtr uintptr, key unsafe.Pointer) *uint64
	expanse_strmap_ins_slot             func(mapPtr uintptr, key unsafe.Pointer) *uint64
	expanse_strmap_len                  func(mapPtr uintptr) uint64
	expanse_strmap_mem_used             func(mapPtr uintptr) uintptr
	expanse_strmap_mem_held             func(mapPtr uintptr) uintptr
	expanse_strmap_shrink_to_fit        func(mapPtr uintptr) uintptr
	expanse_strmap_clear                func(mapPtr uintptr)
	expanse_strmap_first                func(mapPtr uintptr, keyOut unsafe.Pointer, bufLen uintptr, valueOut *uint64) bool
	expanse_strmap_last                 func(mapPtr uintptr, keyOut unsafe.Pointer, bufLen uintptr, valueOut *uint64) bool
	expanse_strmap_next_at_or_after     func(mapPtr uintptr, key, keyOut unsafe.Pointer, bufLen uintptr, valueOut *uint64) bool
	expanse_strmap_next_after           func(mapPtr uintptr, key, keyOut unsafe.Pointer, bufLen uintptr, valueOut *uint64) bool
	expanse_strmap_prev_at_or_before    func(mapPtr uintptr, key, keyOut unsafe.Pointer, bufLen uintptr, valueOut *uint64) bool
	expanse_strmap_prev_before          func(mapPtr uintptr, key, keyOut unsafe.Pointer, bufLen uintptr, valueOut *uint64) bool
	expanse_strmap_first_ex             func(mapPtr uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_strmap_last_ex              func(mapPtr uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_strmap_next_at_or_after_ex  func(mapPtr uintptr, key, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_strmap_next_after_ex        func(mapPtr uintptr, key, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_strmap_prev_at_or_before_ex func(mapPtr uintptr, key, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_strmap_prev_before_ex       func(mapPtr uintptr, key, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
)

// SyncSet
var (
	expanse_sync_set_new             func() uintptr
	expanse_sync_set_free            func(set uintptr)
	expanse_sync_set_insert          func(set uintptr, key uint64) bool
	expanse_sync_set_remove          func(set uintptr, key uint64) bool
	expanse_sync_set_contains        func(set uintptr, key uint64) bool
	expanse_sync_set_len             func(set uintptr) uint64
	expanse_sync_set_mem_held        func(set uintptr) uintptr
	expanse_sync_set_shrink_to_fit   func(set uintptr) uintptr
	expanse_sync_set_reader_new      func(set uintptr) uintptr
	expanse_sync_set_reader_free     func(reader uintptr)
	expanse_sync_set_reader_contains func(reader uintptr, key uint64) bool
)

// SyncMap
var (
	expanse_sync_map_new                      func() uintptr
	expanse_sync_map_free                     func(mapPtr uintptr)
	expanse_sync_map_insert                   func(mapPtr uintptr, key, value uint64, oldOut *uint64) bool
	expanse_sync_map_get                      func(mapPtr uintptr, key uint64, valueOut *uint64) bool
	expanse_sync_map_remove                   func(mapPtr uintptr, key uint64, oldOut *uint64) bool
	expanse_sync_map_compare_exchange         func(mapPtr uintptr, key uint64, expectedPresent bool, expectedValue uint64, newPresent bool, newValue uint64, observedPresentOut *bool, observedOut *uint64) bool
	expanse_sync_map_get_or_insert            func(mapPtr uintptr, key, value uint64, existingOut *uint64) bool
	expanse_sync_map_len                      func(mapPtr uintptr) uint64
	expanse_sync_map_mem_used                 func(mapPtr uintptr) uintptr
	expanse_sync_map_mem_held                 func(mapPtr uintptr) uintptr
	expanse_sync_map_shrink_to_fit            func(mapPtr uintptr) uintptr
	expanse_sync_map_reader_new               func(mapPtr uintptr) uintptr
	expanse_sync_map_reader_free              func(reader uintptr)
	expanse_sync_map_reader_get               func(reader uintptr, key uint64, valueOut *uint64) bool
	expanse_sync_map_reader_first             func(reader uintptr, keyOut, valueOut *uint64) bool
	expanse_sync_map_reader_last              func(reader uintptr, keyOut, valueOut *uint64) bool
	expanse_sync_map_reader_next_at_or_after  func(reader uintptr, key uint64, keyOut, valueOut *uint64) bool
	expanse_sync_map_reader_next_after        func(reader uintptr, key uint64, keyOut, valueOut *uint64) bool
	expanse_sync_map_reader_prev_at_or_before func(reader uintptr, key uint64, keyOut, valueOut *uint64) bool
	expanse_sync_map_reader_prev_before       func(reader uintptr, key uint64, keyOut, valueOut *uint64) bool
)

// SyncStrMap
var (
	expanse_sync_strmap_new                      func() uintptr
	expanse_sync_strmap_free                     func(mapPtr uintptr)
	expanse_sync_strmap_insert                   func(mapPtr uintptr, key unsafe.Pointer, value uint64, oldOut *uint64) bool
	expanse_sync_strmap_get                      func(mapPtr uintptr, key unsafe.Pointer, valueOut *uint64) bool
	expanse_sync_strmap_contains                 func(mapPtr uintptr, key unsafe.Pointer) bool
	expanse_sync_strmap_remove                   func(mapPtr uintptr, key unsafe.Pointer, oldOut *uint64) bool
	expanse_sync_strmap_len                      func(mapPtr uintptr) uint64
	expanse_sync_strmap_mem_used                 func(mapPtr uintptr) uintptr
	expanse_sync_strmap_mem_held                 func(mapPtr uintptr) uintptr
	expanse_sync_strmap_shrink_to_fit            func(mapPtr uintptr) uintptr
	expanse_sync_strmap_compare_exchange         func(mapPtr uintptr, key unsafe.Pointer, expectedPresent bool, expectedValue uint64, newPresent bool, newValue uint64, observedPresentOut *bool, observedOut *uint64) bool
	expanse_sync_strmap_get_or_insert            func(mapPtr uintptr, key unsafe.Pointer, value uint64, existingOut *uint64) bool
	expanse_sync_strmap_reader_new               func(mapPtr uintptr) uintptr
	expanse_sync_strmap_reader_free              func(reader uintptr)
	expanse_sync_strmap_reader_get               func(reader uintptr, key unsafe.Pointer, valueOut *uint64) bool
	expanse_sync_strmap_reader_contains          func(reader uintptr, key unsafe.Pointer) bool
	expanse_sync_strmap_reader_first             func(reader uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_sync_strmap_reader_last              func(reader uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_sync_strmap_reader_next_at_or_after  func(reader uintptr, key unsafe.Pointer, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_sync_strmap_reader_next_after        func(reader uintptr, key unsafe.Pointer, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_sync_strmap_reader_prev_at_or_before func(reader uintptr, key unsafe.Pointer, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_sync_strmap_reader_prev_before       func(reader uintptr, key unsafe.Pointer, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
)

// SyncBytesMap
var (
	expanse_sync_bytesmap_new              func() uintptr
	expanse_sync_bytesmap_free             func(mapPtr uintptr)
	expanse_sync_bytesmap_insert           func(mapPtr uintptr, key unsafe.Pointer, len uintptr, value uint64, oldOut *uint64) bool
	expanse_sync_bytesmap_get              func(mapPtr uintptr, key unsafe.Pointer, len uintptr, valueOut *uint64) bool
	expanse_sync_bytesmap_contains         func(mapPtr uintptr, key unsafe.Pointer, len uintptr) bool
	expanse_sync_bytesmap_remove           func(mapPtr uintptr, key unsafe.Pointer, len uintptr, oldOut *uint64) bool
	expanse_sync_bytesmap_len              func(mapPtr uintptr) uint64
	expanse_sync_bytesmap_mem_used         func(mapPtr uintptr) uintptr
	expanse_sync_bytesmap_mem_held         func(mapPtr uintptr) uintptr
	expanse_sync_bytesmap_shrink_to_fit    func(mapPtr uintptr) uintptr
	expanse_sync_bytesmap_compare_exchange func(mapPtr uintptr, key unsafe.Pointer, len uintptr, expectedPresent bool, expectedValue uint64, newPresent bool, newValue uint64, observedPresentOut *bool, observedOut *uint64) bool
	expanse_sync_bytesmap_get_or_insert    func(mapPtr uintptr, key unsafe.Pointer, len uintptr, value uint64, existingOut *uint64) bool
	expanse_sync_bytesmap_reader_new       func(mapPtr uintptr) uintptr
	expanse_sync_bytesmap_reader_free      func(reader uintptr)
	expanse_sync_bytesmap_reader_get       func(reader uintptr, key unsafe.Pointer, len uintptr, valueOut *uint64) bool
	expanse_sync_bytesmap_reader_contains  func(reader uintptr, key unsafe.Pointer, len uintptr) bool
)

// SyncOrderedBytesMap
var (
	expanse_sync_ordered_bytesmap_new               func() uintptr
	expanse_sync_ordered_bytesmap_free              func(mapPtr uintptr)
	expanse_sync_ordered_bytesmap_insert            func(mapPtr uintptr, key unsafe.Pointer, len uintptr, value uint64, oldOut *uint64) bool
	expanse_sync_ordered_bytesmap_get               func(mapPtr uintptr, key unsafe.Pointer, len uintptr, valueOut *uint64) bool
	expanse_sync_ordered_bytesmap_contains          func(mapPtr uintptr, key unsafe.Pointer, len uintptr) bool
	expanse_sync_ordered_bytesmap_remove            func(mapPtr uintptr, key unsafe.Pointer, len uintptr, oldOut *uint64) bool
	expanse_sync_ordered_bytesmap_len               func(mapPtr uintptr) uint64
	expanse_sync_ordered_bytesmap_mem_used          func(mapPtr uintptr) uintptr
	expanse_sync_ordered_bytesmap_mem_held          func(mapPtr uintptr) uintptr
	expanse_sync_ordered_bytesmap_shrink_to_fit     func(mapPtr uintptr) uintptr
	expanse_sync_ordered_bytesmap_compare_exchange  func(mapPtr uintptr, key unsafe.Pointer, len uintptr, expectedPresent bool, expectedValue uint64, newPresent bool, newValue uint64, observedPresentOut *bool, observedOut *uint64) bool
	expanse_sync_ordered_bytesmap_get_or_insert     func(mapPtr uintptr, key unsafe.Pointer, len uintptr, value uint64, existingOut *uint64) bool
	expanse_sync_ordered_bytesmap_reader_new        func(mapPtr uintptr) uintptr
	expanse_sync_ordered_bytesmap_reader_free       func(reader uintptr)
	expanse_sync_ordered_bytesmap_reader_get        func(reader uintptr, key unsafe.Pointer, len uintptr, valueOut *uint64) bool
	expanse_sync_ordered_bytesmap_reader_contains   func(reader uintptr, key unsafe.Pointer, len uintptr) bool
	expanse_sync_ordered_bytesmap_first             func(mapPtr uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_sync_ordered_bytesmap_last              func(mapPtr uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_sync_ordered_bytesmap_next_at_or_after  func(mapPtr uintptr, key unsafe.Pointer, len uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_sync_ordered_bytesmap_next_after        func(mapPtr uintptr, key unsafe.Pointer, len uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_sync_ordered_bytesmap_prev_at_or_before func(mapPtr uintptr, key unsafe.Pointer, len uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
	expanse_sync_ordered_bytesmap_prev_before       func(mapPtr uintptr, key unsafe.Pointer, len uintptr, keyOut unsafe.Pointer, bufLen uintptr, requiredLen *uintptr, valueOut *uint64) int32
)

// SyncBlobMap
var (
	expanse_sync_blob_map_new                   func(chunkSize uintptr) uintptr
	expanse_sync_blob_map_new_with_capacity     func(chunkSize, maxCapacity uintptr) uintptr
	expanse_sync_blob_map_free                  func(mapPtr uintptr)
	expanse_sync_blob_map_insert                func(mapPtr uintptr, key uint64, data unsafe.Pointer, len uintptr, hotMeta uint32) int32
	expanse_sync_blob_map_remove                func(mapPtr uintptr, key uint64) bool
	expanse_sync_blob_map_get_into              func(mapPtr uintptr, key uint64, buf unsafe.Pointer, bufLen uintptr, lenOut *uintptr, metaOut *uint32) int32
	expanse_sync_blob_map_get_meta              func(mapPtr uintptr, key uint64, metaOut *uint32) bool
	expanse_sync_blob_map_contains              func(mapPtr uintptr, key uint64) bool
	expanse_sync_blob_map_len                   func(mapPtr uintptr) uint64
	expanse_sync_blob_map_mem_used              func(mapPtr uintptr) uintptr
	expanse_sync_blob_map_mem_used_estimate     func(mapPtr uintptr) uintptr
	expanse_sync_blob_map_mem_held              func(mapPtr uintptr) uintptr
	expanse_sync_blob_map_mem_held_estimate     func(mapPtr uintptr) uintptr
	expanse_sync_blob_map_shrink_to_fit         func(mapPtr uintptr) uintptr
	expanse_sync_blob_map_set_reclaim_at_cap    func(mapPtr uintptr, on bool)
	expanse_sync_blob_map_compact               func(mapPtr uintptr) int32
	expanse_sync_blob_map_compare_exchange      func(mapPtr uintptr, key uint64, expectedPresent bool, expectedData unsafe.Pointer, expectedLen uintptr, expectedMeta uint32, newPresent bool, newData unsafe.Pointer, newLen uintptr, newMeta uint32, observedPresentOut *bool, buf unsafe.Pointer, bufLen uintptr, lenOut *uintptr, metaOut *uint32) int32
	expanse_sync_blob_map_compare_exchange_meta func(mapPtr uintptr, key uint64, expectedPresent bool, expectedMeta uint32, newPresent bool, newMeta uint32, observedPresentOut *bool, observedMetaOut *uint32) int32
	expanse_sync_blob_map_get_or_insert         func(mapPtr uintptr, key uint64, data unsafe.Pointer, len uintptr, hotMeta uint32, buf unsafe.Pointer, bufLen uintptr, lenOut *uintptr, metaOut *uint32) int32
	expanse_sync_blob_map_reader_new            func(mapPtr uintptr) uintptr
	expanse_sync_blob_map_reader_free           func(reader uintptr)
	expanse_sync_blob_map_reader_get_into       func(reader uintptr, key uint64, buf unsafe.Pointer, bufLen uintptr, lenOut *uintptr, metaOut *uint32) int32
	expanse_sync_blob_map_reader_get_meta       func(reader uintptr, key uint64, metaOut *uint32) bool
	expanse_sync_blob_map_reader_contains       func(reader uintptr, key uint64) bool
)

// BlobView layout matching ExpanseBlobView in expanse.h
type blobView struct {
	ptr      unsafe.Pointer
	len      uintptr
	hotMeta  uint32
	isInline bool
	_        [3]byte
}

// BlobMap
var (
	expanse_blob_map_new                func(chunkSize uintptr) uintptr
	expanse_blob_map_new_with_capacity  func(chunkSize, maxCapacity uintptr) uintptr
	expanse_blob_map_set_reclaim_at_cap func(mapPtr uintptr, on bool)
	expanse_blob_map_insert_ex          func(mapPtr uintptr, key uint64, data unsafe.Pointer, len uintptr, hotMeta uint32) int32
	expanse_blob_map_arena_stats        func(mapPtr uintptr, stats *BlobArenaStats, statsSize uintptr) int32
	expanse_blob_map_free               func(mapPtr uintptr)
	expanse_blob_map_insert             func(mapPtr uintptr, key uint64, data unsafe.Pointer, len uintptr, hotMeta uint32) bool
	expanse_blob_map_remove             func(mapPtr uintptr, key uint64) bool
	expanse_blob_map_get                func(mapPtr uintptr, key uint64, outView *blobView) bool
	expanse_blob_map_get_into           func(mapPtr uintptr, key uint64, buf unsafe.Pointer, bufLen uintptr, outLen *uintptr, outMeta *uint32) bool
	expanse_blob_map_scan_filtered      func(mapPtr uintptr, startKey, endKey uint64, predicate uintptr, callback uintptr, userCtx unsafe.Pointer) uintptr
	expanse_blob_map_compact            func(mapPtr uintptr) bool
	expanse_blob_map_len                func(mapPtr uintptr) uint64
	expanse_blob_map_mem_used           func(mapPtr uintptr) uintptr
	expanse_blob_map_clear              func(mapPtr uintptr)
	expanse_blob_map_contains_key       func(mapPtr uintptr, key uint64) bool
	expanse_blob_map_contains           func(mapPtr uintptr, key uint64) bool
)

var prunePredicateCallbackPtr uintptr

type pruneContext struct {
	predicate func(key uint64, hotMeta uint32) bool
	toRemove  []uint64
}

func goPrunePredicatePurego(key uint64, hotMeta uint32, ctx unsafe.Pointer) uintptr {
	if ctx == nil {
		return 0
	}
	target := (*pruneContext)(ctx)
	if target.predicate != nil && target.predicate(key, hotMeta) {
		target.toRemove = append(target.toRemove, key)
	}
	return 0
}

func initCallbacks() {
	prunePredicateCallbackPtr = purego.NewCallback(goPrunePredicatePurego)
}

func bindSymbols(h *LibraryHandle) error {
	symbols := []struct {
		fptr any
		name string
	}{
		// Identity
		{&expanse_version, "expanse_version"},

		// Set
		{&expanse_set_new, "expanse_set_new"},
		{&expanse_set_free, "expanse_set_free"},
		{&expanse_set_insert, "expanse_set_insert"},
		{&expanse_set_remove, "expanse_set_remove"},
		{&expanse_set_contains, "expanse_set_contains"},
		{&expanse_set_len, "expanse_set_len"},
		{&expanse_set_mem_used, "expanse_set_mem_used"},
		{&expanse_set_mem_held, "expanse_set_mem_held"},
		{&expanse_set_shrink_to_fit, "expanse_set_shrink_to_fit"},
		{&expanse_set_clear, "expanse_set_clear"},
		{&expanse_set_first, "expanse_set_first"},
		{&expanse_set_last, "expanse_set_last"},
		{&expanse_set_next_at_or_after, "expanse_set_next_at_or_after"},
		{&expanse_set_next_after, "expanse_set_next_after"},
		{&expanse_set_prev_at_or_before, "expanse_set_prev_at_or_before"},
		{&expanse_set_prev_before, "expanse_set_prev_before"},
		{&expanse_set_count_below, "expanse_set_count_below"},
		{&expanse_set_count_range, "expanse_set_count_range"},
		{&expanse_set_by_count, "expanse_set_by_count"},
		{&expanse_set_contains_batch, "expanse_set_contains_batch"},
		{&expanse_set_validate, "expanse_set_validate"},

		// Map
		{&expanse_map_new, "expanse_map_new"},
		{&expanse_map_free, "expanse_map_free"},
		{&expanse_map_insert, "expanse_map_insert"},
		{&expanse_map_get, "expanse_map_get"},
		{&expanse_map_contains, "expanse_map_contains"},
		{&expanse_map_get_batch, "expanse_map_get_batch"},
		{&expanse_map_remove, "expanse_map_remove"},
		{&expanse_map_len, "expanse_map_len"},
		{&expanse_map_mem_used, "expanse_map_mem_used"},
		{&expanse_map_mem_held, "expanse_map_mem_held"},
		{&expanse_map_shrink_to_fit, "expanse_map_shrink_to_fit"},
		{&expanse_map_clear, "expanse_map_clear"},
		{&expanse_map_validate, "expanse_map_validate"},
		{&expanse_map_validate_explain, "expanse_map_validate_explain"},
		{&expanse_map_slot, "expanse_map_slot"},
		{&expanse_map_ins_slot, "expanse_map_ins_slot"},
		{&expanse_map_first, "expanse_map_first"},
		{&expanse_map_last, "expanse_map_last"},
		{&expanse_map_next_at_or_after, "expanse_map_next_at_or_after"},
		{&expanse_map_next_after, "expanse_map_next_after"},
		{&expanse_map_prev_at_or_before, "expanse_map_prev_at_or_before"},
		{&expanse_map_prev_before, "expanse_map_prev_before"},
		{&expanse_map_count_below, "expanse_map_count_below"},
		{&expanse_map_count_range, "expanse_map_count_range"},
		{&expanse_map_by_count, "expanse_map_by_count"},

		// BytesMap
		{&expanse_bytesmap_new, "expanse_bytesmap_new"},
		{&expanse_bytesmap_free, "expanse_bytesmap_free"},
		{&expanse_bytesmap_insert, "expanse_bytesmap_insert"},
		{&expanse_bytesmap_get, "expanse_bytesmap_get"},
		{&expanse_bytesmap_contains, "expanse_bytesmap_contains"},
		{&expanse_bytesmap_remove, "expanse_bytesmap_remove"},
		{&expanse_bytesmap_slot, "expanse_bytesmap_slot"},
		{&expanse_bytesmap_ins_slot, "expanse_bytesmap_ins_slot"},
		{&expanse_bytesmap_len, "expanse_bytesmap_len"},
		{&expanse_bytesmap_mem_used, "expanse_bytesmap_mem_used"},
		{&expanse_bytesmap_clear, "expanse_bytesmap_clear"},
		{&expanse_bytesmap_for_each, "expanse_bytesmap_for_each"},

		// OrderedBytesMap
		{&expanse_ordered_bytesmap_new, "expanse_ordered_bytesmap_new"},
		{&expanse_ordered_bytesmap_free, "expanse_ordered_bytesmap_free"},
		{&expanse_ordered_bytesmap_insert, "expanse_ordered_bytesmap_insert"},
		{&expanse_ordered_bytesmap_get, "expanse_ordered_bytesmap_get"},
		{&expanse_ordered_bytesmap_contains, "expanse_ordered_bytesmap_contains"},
		{&expanse_ordered_bytesmap_remove, "expanse_ordered_bytesmap_remove"},
		{&expanse_ordered_bytesmap_slot, "expanse_ordered_bytesmap_slot"},
		{&expanse_ordered_bytesmap_ins_slot, "expanse_ordered_bytesmap_ins_slot"},
		{&expanse_ordered_bytesmap_len, "expanse_ordered_bytesmap_len"},
		{&expanse_ordered_bytesmap_mem_used, "expanse_ordered_bytesmap_mem_used"},
		{&expanse_ordered_bytesmap_mem_held, "expanse_ordered_bytesmap_mem_held"},
		{&expanse_ordered_bytesmap_shrink_to_fit, "expanse_ordered_bytesmap_shrink_to_fit"},
		{&expanse_ordered_bytesmap_clear, "expanse_ordered_bytesmap_clear"},
		{&expanse_ordered_bytesmap_first, "expanse_ordered_bytesmap_first"},
		{&expanse_ordered_bytesmap_last, "expanse_ordered_bytesmap_last"},
		{&expanse_ordered_bytesmap_next_at_or_after, "expanse_ordered_bytesmap_next_at_or_after"},
		{&expanse_ordered_bytesmap_next_after, "expanse_ordered_bytesmap_next_after"},
		{&expanse_ordered_bytesmap_prev_at_or_before, "expanse_ordered_bytesmap_prev_at_or_before"},
		{&expanse_ordered_bytesmap_prev_before, "expanse_ordered_bytesmap_prev_before"},

		// DnsMap
		{&expanse_dnsmap_new, "expanse_dnsmap_new"},
		{&expanse_dnsmap_free, "expanse_dnsmap_free"},
		{&expanse_dnsmap_insert, "expanse_dnsmap_insert"},
		{&expanse_dnsmap_get, "expanse_dnsmap_get"},
		{&expanse_dnsmap_remove, "expanse_dnsmap_remove"},
		{&expanse_dnsmap_len, "expanse_dnsmap_len"},
		{&expanse_dnsmap_mem_used, "expanse_dnsmap_mem_used"},
		{&expanse_dnsmap_shrink_to_fit, "expanse_dnsmap_shrink_to_fit"},
		{&expanse_dnsmap_closest_encloser, "expanse_dnsmap_closest_encloser"},
		{&expanse_dnsmap_predecessor, "expanse_dnsmap_predecessor"},
		{&expanse_dnsmap_predecessor_name, "expanse_dnsmap_predecessor_name"},
		{&expanse_dnsmap_first_name, "expanse_dnsmap_first_name"},
		{&expanse_dnsmap_successor_name, "expanse_dnsmap_successor_name"},
		{&expanse_dnsmap_clear, "expanse_dnsmap_clear"},

		// StrMap
		{&expanse_strmap_new, "expanse_strmap_new"},
		{&expanse_strmap_free, "expanse_strmap_free"},
		{&expanse_strmap_insert, "expanse_strmap_insert"},
		{&expanse_strmap_get, "expanse_strmap_get"},
		{&expanse_strmap_contains, "expanse_strmap_contains"},
		{&expanse_strmap_remove, "expanse_strmap_remove"},
		{&expanse_strmap_slot, "expanse_strmap_slot"},
		{&expanse_strmap_ins_slot, "expanse_strmap_ins_slot"},
		{&expanse_strmap_len, "expanse_strmap_len"},
		{&expanse_strmap_mem_used, "expanse_strmap_mem_used"},
		{&expanse_strmap_mem_held, "expanse_strmap_mem_held"},
		{&expanse_strmap_shrink_to_fit, "expanse_strmap_shrink_to_fit"},
		{&expanse_strmap_clear, "expanse_strmap_clear"},
		{&expanse_strmap_first, "expanse_strmap_first"},
		{&expanse_strmap_last, "expanse_strmap_last"},
		{&expanse_strmap_next_at_or_after, "expanse_strmap_next_at_or_after"},
		{&expanse_strmap_next_after, "expanse_strmap_next_after"},
		{&expanse_strmap_prev_at_or_before, "expanse_strmap_prev_at_or_before"},
		{&expanse_strmap_prev_before, "expanse_strmap_prev_before"},
		{&expanse_strmap_first_ex, "expanse_strmap_first_ex"},
		{&expanse_strmap_last_ex, "expanse_strmap_last_ex"},
		{&expanse_strmap_next_at_or_after_ex, "expanse_strmap_next_at_or_after_ex"},
		{&expanse_strmap_next_after_ex, "expanse_strmap_next_after_ex"},
		{&expanse_strmap_prev_at_or_before_ex, "expanse_strmap_prev_at_or_before_ex"},
		{&expanse_strmap_prev_before_ex, "expanse_strmap_prev_before_ex"},

		// SyncSet
		{&expanse_sync_set_new, "expanse_sync_set_new"},
		{&expanse_sync_set_free, "expanse_sync_set_free"},
		{&expanse_sync_set_insert, "expanse_sync_set_insert"},
		{&expanse_sync_set_remove, "expanse_sync_set_remove"},
		{&expanse_sync_set_contains, "expanse_sync_set_contains"},
		{&expanse_sync_set_len, "expanse_sync_set_len"},
		{&expanse_sync_set_mem_held, "expanse_sync_set_mem_held"},
		{&expanse_sync_set_shrink_to_fit, "expanse_sync_set_shrink_to_fit"},
		{&expanse_sync_set_reader_new, "expanse_sync_set_reader_new"},
		{&expanse_sync_set_reader_free, "expanse_sync_set_reader_free"},
		{&expanse_sync_set_reader_contains, "expanse_sync_set_reader_contains"},

		// SyncMap
		{&expanse_sync_map_new, "expanse_sync_map_new"},
		{&expanse_sync_map_free, "expanse_sync_map_free"},
		{&expanse_sync_map_insert, "expanse_sync_map_insert"},
		{&expanse_sync_map_get, "expanse_sync_map_get"},
		{&expanse_sync_map_remove, "expanse_sync_map_remove"},
		{&expanse_sync_map_compare_exchange, "expanse_sync_map_compare_exchange"},
		{&expanse_sync_map_get_or_insert, "expanse_sync_map_get_or_insert"},
		{&expanse_sync_map_len, "expanse_sync_map_len"},
		{&expanse_sync_map_mem_used, "expanse_sync_map_mem_used"},
		{&expanse_sync_map_mem_held, "expanse_sync_map_mem_held"},
		{&expanse_sync_map_shrink_to_fit, "expanse_sync_map_shrink_to_fit"},
		{&expanse_sync_map_reader_new, "expanse_sync_map_reader_new"},
		{&expanse_sync_map_reader_free, "expanse_sync_map_reader_free"},
		{&expanse_sync_map_reader_get, "expanse_sync_map_reader_get"},
		{&expanse_sync_map_reader_first, "expanse_sync_map_reader_first"},
		{&expanse_sync_map_reader_last, "expanse_sync_map_reader_last"},
		{&expanse_sync_map_reader_next_at_or_after, "expanse_sync_map_reader_next_at_or_after"},
		{&expanse_sync_map_reader_next_after, "expanse_sync_map_reader_next_after"},
		{&expanse_sync_map_reader_prev_at_or_before, "expanse_sync_map_reader_prev_at_or_before"},
		{&expanse_sync_map_reader_prev_before, "expanse_sync_map_reader_prev_before"},

		// BlobMap
		{&expanse_blob_map_new, "expanse_blob_map_new"},
		{&expanse_blob_map_new_with_capacity, "expanse_blob_map_new_with_capacity"},
		{&expanse_blob_map_set_reclaim_at_cap, "expanse_blob_map_set_reclaim_at_cap"},
		{&expanse_blob_map_insert_ex, "expanse_blob_map_insert_ex"},
		{&expanse_blob_map_arena_stats, "expanse_blob_map_arena_stats"},
		{&expanse_blob_map_free, "expanse_blob_map_free"},
		{&expanse_blob_map_insert, "expanse_blob_map_insert"},
		{&expanse_blob_map_remove, "expanse_blob_map_remove"},
		{&expanse_blob_map_get, "expanse_blob_map_get"},
		{&expanse_blob_map_get_into, "expanse_blob_map_get_into"},
		{&expanse_blob_map_scan_filtered, "expanse_blob_map_scan_filtered"},
		{&expanse_blob_map_compact, "expanse_blob_map_compact"},
		{&expanse_blob_map_len, "expanse_blob_map_len"},
		{&expanse_blob_map_mem_used, "expanse_blob_map_mem_used"},
		{&expanse_blob_map_clear, "expanse_blob_map_clear"},
		{&expanse_blob_map_contains_key, "expanse_blob_map_contains_key"},
		{&expanse_blob_map_contains, "expanse_blob_map_contains"},
		// SyncStrMap
		{&expanse_sync_strmap_new, "expanse_sync_strmap_new"},
		{&expanse_sync_strmap_free, "expanse_sync_strmap_free"},
		{&expanse_sync_strmap_insert, "expanse_sync_strmap_insert"},
		{&expanse_sync_strmap_get, "expanse_sync_strmap_get"},
		{&expanse_sync_strmap_contains, "expanse_sync_strmap_contains"},
		{&expanse_sync_strmap_remove, "expanse_sync_strmap_remove"},
		{&expanse_sync_strmap_len, "expanse_sync_strmap_len"},
		{&expanse_sync_strmap_mem_used, "expanse_sync_strmap_mem_used"},
		{&expanse_sync_strmap_mem_held, "expanse_sync_strmap_mem_held"},
		{&expanse_sync_strmap_shrink_to_fit, "expanse_sync_strmap_shrink_to_fit"},
		{&expanse_sync_strmap_compare_exchange, "expanse_sync_strmap_compare_exchange"},
		{&expanse_sync_strmap_get_or_insert, "expanse_sync_strmap_get_or_insert"},
		{&expanse_sync_strmap_reader_new, "expanse_sync_strmap_reader_new"},
		{&expanse_sync_strmap_reader_free, "expanse_sync_strmap_reader_free"},
		{&expanse_sync_strmap_reader_get, "expanse_sync_strmap_reader_get"},
		{&expanse_sync_strmap_reader_contains, "expanse_sync_strmap_reader_contains"},
		{&expanse_sync_strmap_reader_first, "expanse_sync_strmap_reader_first"},
		{&expanse_sync_strmap_reader_last, "expanse_sync_strmap_reader_last"},
		{&expanse_sync_strmap_reader_next_at_or_after, "expanse_sync_strmap_reader_next_at_or_after"},
		{&expanse_sync_strmap_reader_next_after, "expanse_sync_strmap_reader_next_after"},
		{&expanse_sync_strmap_reader_prev_at_or_before, "expanse_sync_strmap_reader_prev_at_or_before"},
		{&expanse_sync_strmap_reader_prev_before, "expanse_sync_strmap_reader_prev_before"},

		// SyncBytesMap
		{&expanse_sync_bytesmap_new, "expanse_sync_bytesmap_new"},
		{&expanse_sync_bytesmap_free, "expanse_sync_bytesmap_free"},
		{&expanse_sync_bytesmap_insert, "expanse_sync_bytesmap_insert"},
		{&expanse_sync_bytesmap_get, "expanse_sync_bytesmap_get"},
		{&expanse_sync_bytesmap_contains, "expanse_sync_bytesmap_contains"},
		{&expanse_sync_bytesmap_remove, "expanse_sync_bytesmap_remove"},
		{&expanse_sync_bytesmap_len, "expanse_sync_bytesmap_len"},
		{&expanse_sync_bytesmap_mem_used, "expanse_sync_bytesmap_mem_used"},
		{&expanse_sync_bytesmap_mem_held, "expanse_sync_bytesmap_mem_held"},
		{&expanse_sync_bytesmap_shrink_to_fit, "expanse_sync_bytesmap_shrink_to_fit"},
		{&expanse_sync_bytesmap_compare_exchange, "expanse_sync_bytesmap_compare_exchange"},
		{&expanse_sync_bytesmap_get_or_insert, "expanse_sync_bytesmap_get_or_insert"},
		{&expanse_sync_bytesmap_reader_new, "expanse_sync_bytesmap_reader_new"},
		{&expanse_sync_bytesmap_reader_free, "expanse_sync_bytesmap_reader_free"},
		{&expanse_sync_bytesmap_reader_get, "expanse_sync_bytesmap_reader_get"},
		{&expanse_sync_bytesmap_reader_contains, "expanse_sync_bytesmap_reader_contains"},

		// SyncOrderedBytesMap
		{&expanse_sync_ordered_bytesmap_new, "expanse_sync_ordered_bytesmap_new"},
		{&expanse_sync_ordered_bytesmap_free, "expanse_sync_ordered_bytesmap_free"},
		{&expanse_sync_ordered_bytesmap_insert, "expanse_sync_ordered_bytesmap_insert"},
		{&expanse_sync_ordered_bytesmap_get, "expanse_sync_ordered_bytesmap_get"},
		{&expanse_sync_ordered_bytesmap_contains, "expanse_sync_ordered_bytesmap_contains"},
		{&expanse_sync_ordered_bytesmap_remove, "expanse_sync_ordered_bytesmap_remove"},
		{&expanse_sync_ordered_bytesmap_len, "expanse_sync_ordered_bytesmap_len"},
		{&expanse_sync_ordered_bytesmap_mem_used, "expanse_sync_ordered_bytesmap_mem_used"},
		{&expanse_sync_ordered_bytesmap_mem_held, "expanse_sync_ordered_bytesmap_mem_held"},
		{&expanse_sync_ordered_bytesmap_shrink_to_fit, "expanse_sync_ordered_bytesmap_shrink_to_fit"},
		{&expanse_sync_ordered_bytesmap_compare_exchange, "expanse_sync_ordered_bytesmap_compare_exchange"},
		{&expanse_sync_ordered_bytesmap_get_or_insert, "expanse_sync_ordered_bytesmap_get_or_insert"},
		{&expanse_sync_ordered_bytesmap_reader_new, "expanse_sync_ordered_bytesmap_reader_new"},
		{&expanse_sync_ordered_bytesmap_reader_free, "expanse_sync_ordered_bytesmap_reader_free"},
		{&expanse_sync_ordered_bytesmap_reader_get, "expanse_sync_ordered_bytesmap_reader_get"},
		{&expanse_sync_ordered_bytesmap_reader_contains, "expanse_sync_ordered_bytesmap_reader_contains"},
		{&expanse_sync_ordered_bytesmap_first, "expanse_sync_ordered_bytesmap_first"},
		{&expanse_sync_ordered_bytesmap_last, "expanse_sync_ordered_bytesmap_last"},
		{&expanse_sync_ordered_bytesmap_next_at_or_after, "expanse_sync_ordered_bytesmap_next_at_or_after"},
		{&expanse_sync_ordered_bytesmap_next_after, "expanse_sync_ordered_bytesmap_next_after"},
		{&expanse_sync_ordered_bytesmap_prev_at_or_before, "expanse_sync_ordered_bytesmap_prev_at_or_before"},
		{&expanse_sync_ordered_bytesmap_prev_before, "expanse_sync_ordered_bytesmap_prev_before"},

		// SyncBlobMap
		{&expanse_sync_blob_map_new, "expanse_sync_blob_map_new"},
		{&expanse_sync_blob_map_new_with_capacity, "expanse_sync_blob_map_new_with_capacity"},
		{&expanse_sync_blob_map_free, "expanse_sync_blob_map_free"},
		{&expanse_sync_blob_map_insert, "expanse_sync_blob_map_insert"},
		{&expanse_sync_blob_map_remove, "expanse_sync_blob_map_remove"},
		{&expanse_sync_blob_map_get_into, "expanse_sync_blob_map_get_into"},
		{&expanse_sync_blob_map_get_meta, "expanse_sync_blob_map_get_meta"},
		{&expanse_sync_blob_map_contains, "expanse_sync_blob_map_contains"},
		{&expanse_sync_blob_map_len, "expanse_sync_blob_map_len"},
		{&expanse_sync_blob_map_mem_used, "expanse_sync_blob_map_mem_used"},
		{&expanse_sync_blob_map_mem_used_estimate, "expanse_sync_blob_map_mem_used_estimate"},
		{&expanse_sync_blob_map_mem_held, "expanse_sync_blob_map_mem_held"},
		{&expanse_sync_blob_map_mem_held_estimate, "expanse_sync_blob_map_mem_held_estimate"},
		{&expanse_sync_blob_map_shrink_to_fit, "expanse_sync_blob_map_shrink_to_fit"},
		{&expanse_sync_blob_map_set_reclaim_at_cap, "expanse_sync_blob_map_set_reclaim_at_cap"},
		{&expanse_sync_blob_map_compact, "expanse_sync_blob_map_compact"},
		{&expanse_sync_blob_map_compare_exchange, "expanse_sync_blob_map_compare_exchange"},
		{&expanse_sync_blob_map_compare_exchange_meta, "expanse_sync_blob_map_compare_exchange_meta"},
		{&expanse_sync_blob_map_get_or_insert, "expanse_sync_blob_map_get_or_insert"},
		{&expanse_sync_blob_map_reader_new, "expanse_sync_blob_map_reader_new"},
		{&expanse_sync_blob_map_reader_free, "expanse_sync_blob_map_reader_free"},
		{&expanse_sync_blob_map_reader_get_into, "expanse_sync_blob_map_reader_get_into"},
		{&expanse_sync_blob_map_reader_get_meta, "expanse_sync_blob_map_reader_get_meta"},
		{&expanse_sync_blob_map_reader_contains, "expanse_sync_blob_map_reader_contains"},
	}

	for _, s := range symbols {
		if err := h.registerFunc(s.fptr, s.name); err != nil {
			return err
		}
	}
	return nil
}
