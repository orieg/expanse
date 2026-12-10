package io.github.orieg.expanse.internal;

import java.lang.foreign.FunctionDescriptor;
import java.lang.foreign.Linker;
import java.lang.foreign.MemorySegment;
import java.lang.foreign.SymbolLookup;
import java.lang.foreign.ValueLayout;
import java.lang.invoke.MethodHandle;

/**
 * Low-level Project Panama FFM binding definitions for the modern libexpanse C API.
 * Holds exact MethodHandles bound to C function downcalls with zero JNI overhead.
 */
public final class ExpanseNative {

    private static final Linker LINKER = Linker.nativeLinker();
    private static final SymbolLookup LOOKUP = NativeLoader.getSymbolLookup();

    // Version
    public static final MethodHandle MH_expanse_version;

    // Set
    public static final MethodHandle MH_expanse_set_new;
    public static final MethodHandle MH_expanse_set_free;
    public static final MethodHandle MH_expanse_set_insert;
    public static final MethodHandle MH_expanse_set_remove;
    public static final MethodHandle MH_expanse_set_contains;
    public static final MethodHandle MH_expanse_set_len;
    public static final MethodHandle MH_expanse_set_mem_used;
    public static final MethodHandle MH_expanse_set_mem_held;
    public static final MethodHandle MH_expanse_set_shrink_to_fit;
    public static final MethodHandle MH_expanse_set_clear;
    public static final MethodHandle MH_expanse_set_first;
    public static final MethodHandle MH_expanse_set_last;
    public static final MethodHandle MH_expanse_set_next_at_or_after;
    public static final MethodHandle MH_expanse_set_next_after;
    public static final MethodHandle MH_expanse_set_prev_at_or_before;
    public static final MethodHandle MH_expanse_set_prev_before;
    public static final MethodHandle MH_expanse_set_count_below;
    public static final MethodHandle MH_expanse_set_count_range;
    public static final MethodHandle MH_expanse_set_by_count;
    public static final MethodHandle MH_expanse_set_contains_batch;
    public static final MethodHandle MH_expanse_set_validate;

    // Map
    public static final MethodHandle MH_expanse_map_new;
    public static final MethodHandle MH_expanse_map_free;
    public static final MethodHandle MH_expanse_map_insert;
    public static final MethodHandle MH_expanse_map_get;
    public static final MethodHandle MH_expanse_map_get_batch;
    public static final MethodHandle MH_expanse_map_remove;
    public static final MethodHandle MH_expanse_map_len;
    public static final MethodHandle MH_expanse_map_mem_used;
    public static final MethodHandle MH_expanse_map_mem_held;
    public static final MethodHandle MH_expanse_map_shrink_to_fit;
    public static final MethodHandle MH_expanse_map_clear;
    public static final MethodHandle MH_expanse_map_slot;
    public static final MethodHandle MH_expanse_map_ins_slot;
    public static final MethodHandle MH_expanse_map_first;
    public static final MethodHandle MH_expanse_map_last;
    public static final MethodHandle MH_expanse_map_next_at_or_after;
    public static final MethodHandle MH_expanse_map_next_after;
    public static final MethodHandle MH_expanse_map_prev_at_or_before;
    public static final MethodHandle MH_expanse_map_prev_before;
    public static final MethodHandle MH_expanse_map_count_below;
    public static final MethodHandle MH_expanse_map_count_range;
    public static final MethodHandle MH_expanse_map_by_count;
    public static final MethodHandle MH_expanse_map_contains;
    public static final MethodHandle MH_expanse_map_validate;
    public static final MethodHandle MH_expanse_map_validate_explain;

    // BytesMap
    public static final MethodHandle MH_expanse_bytesmap_new;
    public static final MethodHandle MH_expanse_bytesmap_free;
    public static final MethodHandle MH_expanse_bytesmap_insert;
    public static final MethodHandle MH_expanse_bytesmap_get;
    public static final MethodHandle MH_expanse_bytesmap_contains;
    public static final MethodHandle MH_expanse_bytesmap_remove;
    public static final MethodHandle MH_expanse_bytesmap_slot;
    public static final MethodHandle MH_expanse_bytesmap_ins_slot;
    public static final MethodHandle MH_expanse_bytesmap_len;
    public static final MethodHandle MH_expanse_bytesmap_mem_used;
    public static final MethodHandle MH_expanse_bytesmap_clear;
    public static final MethodHandle MH_expanse_bytesmap_for_each;
    public static final MethodHandle MH_expanse_ordered_bytesmap_new;
    public static final MethodHandle MH_expanse_ordered_bytesmap_free;
    public static final MethodHandle MH_expanse_ordered_bytesmap_insert;
    public static final MethodHandle MH_expanse_ordered_bytesmap_get;
    public static final MethodHandle MH_expanse_ordered_bytesmap_contains;
    public static final MethodHandle MH_expanse_ordered_bytesmap_remove;
    public static final MethodHandle MH_expanse_ordered_bytesmap_slot;
    public static final MethodHandle MH_expanse_ordered_bytesmap_ins_slot;
    public static final MethodHandle MH_expanse_ordered_bytesmap_len;
    public static final MethodHandle MH_expanse_ordered_bytesmap_mem_used;
    public static final MethodHandle MH_expanse_ordered_bytesmap_mem_held;
    public static final MethodHandle MH_expanse_ordered_bytesmap_shrink_to_fit;
    public static final MethodHandle MH_expanse_ordered_bytesmap_clear;
    public static final MethodHandle MH_expanse_ordered_bytesmap_first;
    public static final MethodHandle MH_expanse_ordered_bytesmap_last;
    public static final MethodHandle MH_expanse_ordered_bytesmap_next_at_or_after;
    public static final MethodHandle MH_expanse_ordered_bytesmap_next_after;
    public static final MethodHandle MH_expanse_ordered_bytesmap_prev_at_or_before;
    public static final MethodHandle MH_expanse_ordered_bytesmap_prev_before;

    // DnsMap
    public static final MethodHandle MH_expanse_dnsmap_new;
    public static final MethodHandle MH_expanse_dnsmap_free;
    public static final MethodHandle MH_expanse_dnsmap_insert;
    public static final MethodHandle MH_expanse_dnsmap_get;
    public static final MethodHandle MH_expanse_dnsmap_remove;
    public static final MethodHandle MH_expanse_dnsmap_len;
    public static final MethodHandle MH_expanse_dnsmap_mem_used;
    public static final MethodHandle MH_expanse_dnsmap_shrink_to_fit;
    public static final MethodHandle MH_expanse_dnsmap_closest_encloser;
    public static final MethodHandle MH_expanse_dnsmap_predecessor;
    public static final MethodHandle MH_expanse_dnsmap_predecessor_name;
    public static final MethodHandle MH_expanse_dnsmap_first_name;
    public static final MethodHandle MH_expanse_dnsmap_successor_name;
    public static final MethodHandle MH_expanse_dnsmap_clear;

    // StrMap
    public static final MethodHandle MH_expanse_strmap_new;
    public static final MethodHandle MH_expanse_strmap_free;
    public static final MethodHandle MH_expanse_strmap_insert;
    public static final MethodHandle MH_expanse_strmap_get;
    public static final MethodHandle MH_expanse_strmap_contains;
    public static final MethodHandle MH_expanse_strmap_remove;
    public static final MethodHandle MH_expanse_strmap_slot;
    public static final MethodHandle MH_expanse_strmap_ins_slot;
    public static final MethodHandle MH_expanse_strmap_len;
    public static final MethodHandle MH_expanse_strmap_mem_used;
    public static final MethodHandle MH_expanse_strmap_mem_held;
    public static final MethodHandle MH_expanse_strmap_shrink_to_fit;
    public static final MethodHandle MH_expanse_strmap_clear;
    public static final MethodHandle MH_expanse_strmap_first;
    public static final MethodHandle MH_expanse_strmap_last;
    public static final MethodHandle MH_expanse_strmap_next_at_or_after;
    public static final MethodHandle MH_expanse_strmap_next_after;
    public static final MethodHandle MH_expanse_strmap_prev_at_or_before;
    public static final MethodHandle MH_expanse_strmap_prev_before;
    // Truncation-aware navigation (_ex): return an int status and report the
    // required buffer size through a size_t* out-param.
    public static final MethodHandle MH_expanse_strmap_first_ex;
    public static final MethodHandle MH_expanse_strmap_last_ex;
    public static final MethodHandle MH_expanse_strmap_next_at_or_after_ex;
    public static final MethodHandle MH_expanse_strmap_next_after_ex;
    public static final MethodHandle MH_expanse_strmap_prev_at_or_before_ex;
    public static final MethodHandle MH_expanse_strmap_prev_before_ex;

    // Concurrent Types
    public static final MethodHandle MH_expanse_sync_set_new;
    public static final MethodHandle MH_expanse_sync_set_free;
    public static final MethodHandle MH_expanse_sync_set_insert;
    public static final MethodHandle MH_expanse_sync_set_remove;
    public static final MethodHandle MH_expanse_sync_set_contains;
    public static final MethodHandle MH_expanse_sync_set_len;
    public static final MethodHandle MH_expanse_sync_set_mem_held;
    public static final MethodHandle MH_expanse_sync_set_shrink_to_fit;
    public static final MethodHandle MH_expanse_sync_set_reader_new;
    public static final MethodHandle MH_expanse_sync_set_reader_free;
    public static final MethodHandle MH_expanse_sync_set_reader_contains;

    public static final MethodHandle MH_expanse_sync_map_new;
    public static final MethodHandle MH_expanse_sync_map_free;
    public static final MethodHandle MH_expanse_sync_map_insert;
    public static final MethodHandle MH_expanse_sync_map_get;
    public static final MethodHandle MH_expanse_sync_map_remove;
    public static final MethodHandle MH_expanse_sync_map_compare_exchange;
    public static final MethodHandle MH_expanse_sync_map_get_or_insert;
    public static final MethodHandle MH_expanse_sync_map_len;
    public static final MethodHandle MH_expanse_sync_map_mem_used;
    public static final MethodHandle MH_expanse_sync_map_mem_held;
    public static final MethodHandle MH_expanse_sync_map_shrink_to_fit;
    public static final MethodHandle MH_expanse_sync_map_reader_new;
    public static final MethodHandle MH_expanse_sync_map_reader_free;
    public static final MethodHandle MH_expanse_sync_map_reader_get;
    public static final MethodHandle MH_expanse_sync_map_reader_first;
    public static final MethodHandle MH_expanse_sync_map_reader_last;
    public static final MethodHandle MH_expanse_sync_map_reader_next_at_or_after;
    public static final MethodHandle MH_expanse_sync_map_reader_next_after;
    public static final MethodHandle MH_expanse_sync_map_reader_prev_at_or_before;
    public static final MethodHandle MH_expanse_sync_map_reader_prev_before;

    // Shared string, bytes, ordered-bytes and blob maps (#1538)
    public static final MethodHandle MH_expanse_sync_strmap_new;
    public static final MethodHandle MH_expanse_sync_strmap_free;
    public static final MethodHandle MH_expanse_sync_strmap_insert;
    public static final MethodHandle MH_expanse_sync_strmap_get;
    public static final MethodHandle MH_expanse_sync_strmap_contains;
    public static final MethodHandle MH_expanse_sync_strmap_remove;
    public static final MethodHandle MH_expanse_sync_strmap_len;
    public static final MethodHandle MH_expanse_sync_strmap_mem_used;
    public static final MethodHandle MH_expanse_sync_strmap_mem_held;
    public static final MethodHandle MH_expanse_sync_strmap_shrink_to_fit;
    public static final MethodHandle MH_expanse_sync_strmap_compare_exchange;
    public static final MethodHandle MH_expanse_sync_strmap_get_or_insert;
    public static final MethodHandle MH_expanse_sync_strmap_reader_new;
    public static final MethodHandle MH_expanse_sync_strmap_reader_free;
    public static final MethodHandle MH_expanse_sync_strmap_reader_get;
    public static final MethodHandle MH_expanse_sync_strmap_reader_contains;
    public static final MethodHandle MH_expanse_sync_bytesmap_new;
    public static final MethodHandle MH_expanse_sync_bytesmap_free;
    public static final MethodHandle MH_expanse_sync_bytesmap_insert;
    public static final MethodHandle MH_expanse_sync_bytesmap_get;
    public static final MethodHandle MH_expanse_sync_bytesmap_contains;
    public static final MethodHandle MH_expanse_sync_bytesmap_remove;
    public static final MethodHandle MH_expanse_sync_bytesmap_len;
    public static final MethodHandle MH_expanse_sync_bytesmap_mem_used;
    public static final MethodHandle MH_expanse_sync_bytesmap_mem_held;
    public static final MethodHandle MH_expanse_sync_bytesmap_shrink_to_fit;
    public static final MethodHandle MH_expanse_sync_bytesmap_compare_exchange;
    public static final MethodHandle MH_expanse_sync_bytesmap_get_or_insert;
    public static final MethodHandle MH_expanse_sync_bytesmap_reader_new;
    public static final MethodHandle MH_expanse_sync_bytesmap_reader_free;
    public static final MethodHandle MH_expanse_sync_bytesmap_reader_get;
    public static final MethodHandle MH_expanse_sync_bytesmap_reader_contains;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_new;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_free;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_insert;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_get;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_contains;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_remove;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_len;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_mem_used;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_mem_held;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_shrink_to_fit;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_compare_exchange;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_get_or_insert;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_reader_new;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_reader_free;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_reader_get;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_reader_contains;
    public static final MethodHandle MH_expanse_sync_strmap_reader_first;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_first;
    public static final MethodHandle MH_expanse_sync_strmap_reader_last;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_last;
    public static final MethodHandle MH_expanse_sync_strmap_reader_next_at_or_after;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_next_at_or_after;
    public static final MethodHandle MH_expanse_sync_strmap_reader_next_after;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_next_after;
    public static final MethodHandle MH_expanse_sync_strmap_reader_prev_at_or_before;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_prev_at_or_before;
    public static final MethodHandle MH_expanse_sync_strmap_reader_prev_before;
    public static final MethodHandle MH_expanse_sync_ordered_bytesmap_prev_before;
    public static final MethodHandle MH_expanse_sync_blob_map_new;
    public static final MethodHandle MH_expanse_sync_blob_map_new_with_capacity;
    public static final MethodHandle MH_expanse_sync_blob_map_free;
    public static final MethodHandle MH_expanse_sync_blob_map_insert;
    public static final MethodHandle MH_expanse_sync_blob_map_remove;
    public static final MethodHandle MH_expanse_sync_blob_map_get_into;
    public static final MethodHandle MH_expanse_sync_blob_map_get_meta;
    public static final MethodHandle MH_expanse_sync_blob_map_contains;
    public static final MethodHandle MH_expanse_sync_blob_map_len;
    public static final MethodHandle MH_expanse_sync_blob_map_mem_used;
    public static final MethodHandle MH_expanse_sync_blob_map_mem_used_estimate;
    public static final MethodHandle MH_expanse_sync_blob_map_mem_held;
    public static final MethodHandle MH_expanse_sync_blob_map_mem_held_estimate;
    public static final MethodHandle MH_expanse_sync_blob_map_shrink_to_fit;
    public static final MethodHandle MH_expanse_sync_blob_map_set_reclaim_at_cap;
    public static final MethodHandle MH_expanse_sync_blob_map_compact;
    public static final MethodHandle MH_expanse_sync_blob_map_compare_exchange;
    public static final MethodHandle MH_expanse_sync_blob_map_compare_exchange_meta;
    public static final MethodHandle MH_expanse_sync_blob_map_get_or_insert;
    public static final MethodHandle MH_expanse_sync_blob_map_reader_new;
    public static final MethodHandle MH_expanse_sync_blob_map_reader_free;
    public static final MethodHandle MH_expanse_sync_blob_map_reader_get_into;
    public static final MethodHandle MH_expanse_sync_blob_map_reader_get_meta;
    public static final MethodHandle MH_expanse_sync_blob_map_reader_contains;

    // BlobMap
    public static final MethodHandle MH_expanse_blob_map_new;
    public static final MethodHandle MH_expanse_blob_map_new_with_capacity;
    public static final MethodHandle MH_expanse_blob_map_set_reclaim_at_cap;
    public static final MethodHandle MH_expanse_blob_map_insert_ex;
    public static final MethodHandle MH_expanse_blob_map_arena_stats;
    public static final MethodHandle MH_expanse_blob_map_free;
    public static final MethodHandle MH_expanse_blob_map_insert;
    public static final MethodHandle MH_expanse_blob_map_remove;
    public static final MethodHandle MH_expanse_blob_map_get;
    public static final MethodHandle MH_expanse_blob_map_get_into;
    public static final MethodHandle MH_expanse_blob_map_scan_filtered;
    public static final MethodHandle MH_expanse_blob_map_compact;
    public static final MethodHandle MH_expanse_blob_map_len;
    public static final MethodHandle MH_expanse_blob_map_mem_used;
    public static final MethodHandle MH_expanse_blob_map_clear;
    public static final MethodHandle MH_expanse_blob_map_contains_key;
    public static final MethodHandle MH_expanse_blob_map_contains;

    static {
        // Version
        MH_expanse_version = downcall("expanse_version", FunctionDescriptor.of(ValueLayout.ADDRESS));

        // Set
        MH_expanse_set_new = downcall("expanse_set_new", FunctionDescriptor.of(ValueLayout.ADDRESS));
        MH_expanse_set_free = downcall("expanse_set_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_set_insert = downcall("expanse_set_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_set_remove = downcall("expanse_set_remove", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_set_contains = downcall("expanse_set_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_set_len = downcall("expanse_set_len", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_set_mem_used = downcall("expanse_set_mem_used", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_set_mem_held = downcall("expanse_set_mem_held", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_set_shrink_to_fit = downcall("expanse_set_shrink_to_fit", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_set_clear = downcall("expanse_set_clear", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_set_first = downcall("expanse_set_first", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_set_last = downcall("expanse_set_last", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_set_next_at_or_after = downcall("expanse_set_next_at_or_after", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_set_next_after = downcall("expanse_set_next_after", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_set_prev_at_or_before = downcall("expanse_set_prev_at_or_before", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_set_prev_before = downcall("expanse_set_prev_before", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_set_count_below = downcall("expanse_set_count_below", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_set_count_range = downcall("expanse_set_count_range", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG));
        MH_expanse_set_by_count = downcall("expanse_set_by_count", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_set_contains_batch = downcall("expanse_set_contains_batch", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_set_validate = downcall("expanse_set_validate", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS));

        // Map
        MH_expanse_map_new = downcall("expanse_map_new", FunctionDescriptor.of(ValueLayout.ADDRESS));
        MH_expanse_map_free = downcall("expanse_map_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_map_insert = downcall("expanse_map_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_map_get = downcall("expanse_map_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_map_contains = downcall("expanse_map_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_map_get_batch = downcall("expanse_map_get_batch", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_map_remove = downcall("expanse_map_remove", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_map_len = downcall("expanse_map_len", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_map_mem_used = downcall("expanse_map_mem_used", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_map_mem_held = downcall("expanse_map_mem_held", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_map_shrink_to_fit = downcall("expanse_map_shrink_to_fit", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_map_clear = downcall("expanse_map_clear", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_map_validate = downcall("expanse_map_validate", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS));
        MH_expanse_map_validate_explain = downcall("expanse_map_validate_explain", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_map_slot = downcall("expanse_map_slot", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_map_ins_slot = downcall("expanse_map_ins_slot", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_map_first = downcall("expanse_map_first", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_map_last = downcall("expanse_map_last", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_map_next_at_or_after = downcall("expanse_map_next_at_or_after", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_map_next_after = downcall("expanse_map_next_after", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_map_prev_at_or_before = downcall("expanse_map_prev_at_or_before", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_map_prev_before = downcall("expanse_map_prev_before", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_map_count_below = downcall("expanse_map_count_below", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_map_count_range = downcall("expanse_map_count_range", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG));
        MH_expanse_map_by_count = downcall("expanse_map_by_count", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));

        // BytesMap
        MH_expanse_bytesmap_new = downcall("expanse_bytesmap_new", FunctionDescriptor.of(ValueLayout.ADDRESS));
        MH_expanse_bytesmap_free = downcall("expanse_bytesmap_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_bytesmap_insert = downcall("expanse_bytesmap_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_bytesmap_get = downcall("expanse_bytesmap_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_bytesmap_contains = downcall("expanse_bytesmap_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_bytesmap_remove = downcall("expanse_bytesmap_remove", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_bytesmap_slot = downcall("expanse_bytesmap_slot", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_bytesmap_ins_slot = downcall("expanse_bytesmap_ins_slot", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_bytesmap_len = downcall("expanse_bytesmap_len", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_bytesmap_mem_used = downcall("expanse_bytesmap_mem_used", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_bytesmap_clear = downcall("expanse_bytesmap_clear", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_bytesmap_for_each = downcall("expanse_bytesmap_for_each", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        // OrderedBytesMap (expanse_ordered_bytesmap_t)
        MH_expanse_ordered_bytesmap_new = downcall("expanse_ordered_bytesmap_new", FunctionDescriptor.of(ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_free = downcall("expanse_ordered_bytesmap_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_insert = downcall("expanse_ordered_bytesmap_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_get = downcall("expanse_ordered_bytesmap_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_contains = downcall("expanse_ordered_bytesmap_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_ordered_bytesmap_remove = downcall("expanse_ordered_bytesmap_remove", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_slot = downcall("expanse_ordered_bytesmap_slot", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_ordered_bytesmap_ins_slot = downcall("expanse_ordered_bytesmap_ins_slot", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_ordered_bytesmap_len = downcall("expanse_ordered_bytesmap_len", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_mem_used = downcall("expanse_ordered_bytesmap_mem_used", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_mem_held = downcall("expanse_ordered_bytesmap_mem_held", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_shrink_to_fit = downcall("expanse_ordered_bytesmap_shrink_to_fit", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_clear = downcall("expanse_ordered_bytesmap_clear", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_first = downcall("expanse_ordered_bytesmap_first", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_last = downcall("expanse_ordered_bytesmap_last", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_next_at_or_after = downcall("expanse_ordered_bytesmap_next_at_or_after", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_next_after = downcall("expanse_ordered_bytesmap_next_after", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_prev_at_or_before = downcall("expanse_ordered_bytesmap_prev_at_or_before", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_ordered_bytesmap_prev_before = downcall("expanse_ordered_bytesmap_prev_before", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));

        // DnsMap (expanse_dnsmap_t)
        MH_expanse_dnsmap_new = downcall("expanse_dnsmap_new", FunctionDescriptor.of(ValueLayout.ADDRESS));
        MH_expanse_dnsmap_free = downcall("expanse_dnsmap_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_dnsmap_insert = downcall("expanse_dnsmap_insert", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_dnsmap_get = downcall("expanse_dnsmap_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_dnsmap_remove = downcall("expanse_dnsmap_remove", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_dnsmap_len = downcall("expanse_dnsmap_len", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_dnsmap_mem_used = downcall("expanse_dnsmap_mem_used", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_dnsmap_shrink_to_fit = downcall("expanse_dnsmap_shrink_to_fit", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_dnsmap_closest_encloser = downcall("expanse_dnsmap_closest_encloser", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_dnsmap_predecessor = downcall("expanse_dnsmap_predecessor", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_dnsmap_predecessor_name = downcall("expanse_dnsmap_predecessor_name", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_dnsmap_first_name = downcall("expanse_dnsmap_first_name", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_dnsmap_successor_name = downcall("expanse_dnsmap_successor_name", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_dnsmap_clear = downcall("expanse_dnsmap_clear", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));

        // StrMap
        MH_expanse_strmap_new = downcall("expanse_strmap_new", FunctionDescriptor.of(ValueLayout.ADDRESS));
        MH_expanse_strmap_free = downcall("expanse_strmap_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_strmap_insert = downcall("expanse_strmap_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_strmap_get = downcall("expanse_strmap_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_strmap_contains = downcall("expanse_strmap_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_strmap_remove = downcall("expanse_strmap_remove", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_strmap_slot = downcall("expanse_strmap_slot", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_strmap_ins_slot = downcall("expanse_strmap_ins_slot", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_strmap_len = downcall("expanse_strmap_len", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_strmap_mem_used = downcall("expanse_strmap_mem_used", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_strmap_mem_held = downcall("expanse_strmap_mem_held", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_strmap_shrink_to_fit = downcall("expanse_strmap_shrink_to_fit", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_strmap_clear = downcall("expanse_strmap_clear", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_strmap_first = downcall("expanse_strmap_first", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_strmap_last = downcall("expanse_strmap_last", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_strmap_next_at_or_after = downcall("expanse_strmap_next_at_or_after", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_strmap_next_after = downcall("expanse_strmap_next_after", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_strmap_prev_at_or_before = downcall("expanse_strmap_prev_at_or_before", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_strmap_prev_before = downcall("expanse_strmap_prev_before", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        // _ex variants: int status; (map, [key,] key_out, buf_len, required_len, value_out).
        MH_expanse_strmap_first_ex = downcall("expanse_strmap_first_ex", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_strmap_last_ex = downcall("expanse_strmap_last_ex", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_strmap_next_at_or_after_ex = downcall("expanse_strmap_next_at_or_after_ex", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_strmap_next_after_ex = downcall("expanse_strmap_next_after_ex", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_strmap_prev_at_or_before_ex = downcall("expanse_strmap_prev_at_or_before_ex", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_strmap_prev_before_ex = downcall("expanse_strmap_prev_before_ex", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));

        // Concurrent
        MH_expanse_sync_set_new = downcall("expanse_sync_set_new", FunctionDescriptor.of(ValueLayout.ADDRESS));
        MH_expanse_sync_set_free = downcall("expanse_sync_set_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_sync_set_insert = downcall("expanse_sync_set_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_sync_set_remove = downcall("expanse_sync_set_remove", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_sync_set_contains = downcall("expanse_sync_set_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_sync_set_len = downcall("expanse_sync_set_len", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_set_mem_held = downcall("expanse_sync_set_mem_held", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_set_shrink_to_fit = downcall("expanse_sync_set_shrink_to_fit", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_set_reader_new = downcall("expanse_sync_set_reader_new", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_set_reader_free = downcall("expanse_sync_set_reader_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_sync_set_reader_contains = downcall("expanse_sync_set_reader_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));

        MH_expanse_sync_map_new = downcall("expanse_sync_map_new", FunctionDescriptor.of(ValueLayout.ADDRESS));
        MH_expanse_sync_map_free = downcall("expanse_sync_map_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_sync_map_insert = downcall("expanse_sync_map_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_map_get = downcall("expanse_sync_map_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_map_remove = downcall("expanse_sync_map_remove", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_map_compare_exchange = downcall("expanse_sync_map_compare_exchange", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_BOOLEAN, ValueLayout.JAVA_LONG, ValueLayout.JAVA_BOOLEAN, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_map_get_or_insert = downcall("expanse_sync_map_get_or_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_map_len = downcall("expanse_sync_map_len", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_map_mem_used = downcall("expanse_sync_map_mem_used", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_map_mem_held = downcall("expanse_sync_map_mem_held", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_map_shrink_to_fit = downcall("expanse_sync_map_shrink_to_fit", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_map_reader_new = downcall("expanse_sync_map_reader_new", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_map_reader_free = downcall("expanse_sync_map_reader_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_sync_map_reader_get = downcall("expanse_sync_map_reader_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_map_reader_first = downcall("expanse_sync_map_reader_first", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_map_reader_last = downcall("expanse_sync_map_reader_last", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_map_reader_next_at_or_after = downcall("expanse_sync_map_reader_next_at_or_after", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_map_reader_next_after = downcall("expanse_sync_map_reader_next_after", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_map_reader_prev_at_or_before = downcall("expanse_sync_map_reader_prev_at_or_before", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_map_reader_prev_before = downcall("expanse_sync_map_reader_prev_before", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));

        // BlobMap
        MH_expanse_blob_map_new = downcall("expanse_blob_map_new", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_blob_map_free = downcall("expanse_blob_map_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_blob_map_new_with_capacity = downcall("expanse_blob_map_new_with_capacity", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG));
        MH_expanse_blob_map_set_reclaim_at_cap = downcall("expanse_blob_map_set_reclaim_at_cap", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS, ValueLayout.JAVA_BOOLEAN));
        MH_expanse_blob_map_insert_ex = downcall("expanse_blob_map_insert_ex", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_INT));
        MH_expanse_blob_map_arena_stats = downcall("expanse_blob_map_arena_stats", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_blob_map_insert = downcall("expanse_blob_map_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_INT));
        MH_expanse_blob_map_remove = downcall("expanse_blob_map_remove", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_blob_map_get = downcall("expanse_blob_map_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_blob_map_get_into = downcall("expanse_blob_map_get_into", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_blob_map_scan_filtered = downcall("expanse_blob_map_scan_filtered", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_blob_map_compact = downcall("expanse_blob_map_compact", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS));
        MH_expanse_blob_map_len = downcall("expanse_blob_map_len", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_blob_map_mem_used = downcall("expanse_blob_map_mem_used", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_blob_map_clear = downcall("expanse_blob_map_clear", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_blob_map_contains_key = downcall("expanse_blob_map_contains_key", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_blob_map_contains = downcall("expanse_blob_map_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));

        // Shared string, bytes, ordered-bytes and blob maps (#1538)
        MH_expanse_sync_strmap_new = downcall("expanse_sync_strmap_new", FunctionDescriptor.of(ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_free = downcall("expanse_sync_strmap_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_insert = downcall("expanse_sync_strmap_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_get = downcall("expanse_sync_strmap_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_contains = downcall("expanse_sync_strmap_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_remove = downcall("expanse_sync_strmap_remove", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_len = downcall("expanse_sync_strmap_len", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_mem_used = downcall("expanse_sync_strmap_mem_used", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_mem_held = downcall("expanse_sync_strmap_mem_held", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_shrink_to_fit = downcall("expanse_sync_strmap_shrink_to_fit", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_compare_exchange = downcall("expanse_sync_strmap_compare_exchange", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_BOOLEAN, ValueLayout.JAVA_LONG, ValueLayout.JAVA_BOOLEAN, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_get_or_insert = downcall("expanse_sync_strmap_get_or_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_reader_new = downcall("expanse_sync_strmap_reader_new", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_reader_free = downcall("expanse_sync_strmap_reader_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_reader_get = downcall("expanse_sync_strmap_reader_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_reader_contains = downcall("expanse_sync_strmap_reader_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_new = downcall("expanse_sync_bytesmap_new", FunctionDescriptor.of(ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_free = downcall("expanse_sync_bytesmap_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_insert = downcall("expanse_sync_bytesmap_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_get = downcall("expanse_sync_bytesmap_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_contains = downcall("expanse_sync_bytesmap_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_sync_bytesmap_remove = downcall("expanse_sync_bytesmap_remove", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_len = downcall("expanse_sync_bytesmap_len", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_mem_used = downcall("expanse_sync_bytesmap_mem_used", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_mem_held = downcall("expanse_sync_bytesmap_mem_held", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_shrink_to_fit = downcall("expanse_sync_bytesmap_shrink_to_fit", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_compare_exchange = downcall("expanse_sync_bytesmap_compare_exchange", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_BOOLEAN, ValueLayout.JAVA_LONG, ValueLayout.JAVA_BOOLEAN, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_get_or_insert = downcall("expanse_sync_bytesmap_get_or_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_reader_new = downcall("expanse_sync_bytesmap_reader_new", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_reader_free = downcall("expanse_sync_bytesmap_reader_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_reader_get = downcall("expanse_sync_bytesmap_reader_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_bytesmap_reader_contains = downcall("expanse_sync_bytesmap_reader_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_sync_ordered_bytesmap_new = downcall("expanse_sync_ordered_bytesmap_new", FunctionDescriptor.of(ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_free = downcall("expanse_sync_ordered_bytesmap_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_insert = downcall("expanse_sync_ordered_bytesmap_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_get = downcall("expanse_sync_ordered_bytesmap_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_contains = downcall("expanse_sync_ordered_bytesmap_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_sync_ordered_bytesmap_remove = downcall("expanse_sync_ordered_bytesmap_remove", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_len = downcall("expanse_sync_ordered_bytesmap_len", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_mem_used = downcall("expanse_sync_ordered_bytesmap_mem_used", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_mem_held = downcall("expanse_sync_ordered_bytesmap_mem_held", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_shrink_to_fit = downcall("expanse_sync_ordered_bytesmap_shrink_to_fit", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_compare_exchange = downcall("expanse_sync_ordered_bytesmap_compare_exchange", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_BOOLEAN, ValueLayout.JAVA_LONG, ValueLayout.JAVA_BOOLEAN, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_get_or_insert = downcall("expanse_sync_ordered_bytesmap_get_or_insert", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_reader_new = downcall("expanse_sync_ordered_bytesmap_reader_new", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_reader_free = downcall("expanse_sync_ordered_bytesmap_reader_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_reader_get = downcall("expanse_sync_ordered_bytesmap_reader_get", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_reader_contains = downcall("expanse_sync_ordered_bytesmap_reader_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_sync_strmap_reader_first = downcall("expanse_sync_strmap_reader_first", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_first = downcall("expanse_sync_ordered_bytesmap_first", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_reader_last = downcall("expanse_sync_strmap_reader_last", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_last = downcall("expanse_sync_ordered_bytesmap_last", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_reader_next_at_or_after = downcall("expanse_sync_strmap_reader_next_at_or_after", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_next_at_or_after = downcall("expanse_sync_ordered_bytesmap_next_at_or_after", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_reader_next_after = downcall("expanse_sync_strmap_reader_next_after", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_next_after = downcall("expanse_sync_ordered_bytesmap_next_after", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_reader_prev_at_or_before = downcall("expanse_sync_strmap_reader_prev_at_or_before", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_prev_at_or_before = downcall("expanse_sync_ordered_bytesmap_prev_at_or_before", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_strmap_reader_prev_before = downcall("expanse_sync_strmap_reader_prev_before", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_ordered_bytesmap_prev_before = downcall("expanse_sync_ordered_bytesmap_prev_before", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_new = downcall("expanse_sync_blob_map_new", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_sync_blob_map_new_with_capacity = downcall("expanse_sync_blob_map_new_with_capacity", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_LONG));
        MH_expanse_sync_blob_map_free = downcall("expanse_sync_blob_map_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_insert = downcall("expanse_sync_blob_map_insert", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_INT));
        MH_expanse_sync_blob_map_remove = downcall("expanse_sync_blob_map_remove", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_sync_blob_map_get_into = downcall("expanse_sync_blob_map_get_into", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_get_meta = downcall("expanse_sync_blob_map_get_meta", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_contains = downcall("expanse_sync_blob_map_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
        MH_expanse_sync_blob_map_len = downcall("expanse_sync_blob_map_len", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_mem_used = downcall("expanse_sync_blob_map_mem_used", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_mem_used_estimate = downcall("expanse_sync_blob_map_mem_used_estimate", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_mem_held = downcall("expanse_sync_blob_map_mem_held", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_mem_held_estimate = downcall("expanse_sync_blob_map_mem_held_estimate", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_shrink_to_fit = downcall("expanse_sync_blob_map_shrink_to_fit", FunctionDescriptor.of(ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_set_reclaim_at_cap = downcall("expanse_sync_blob_map_set_reclaim_at_cap", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS, ValueLayout.JAVA_BOOLEAN));
        MH_expanse_sync_blob_map_compact = downcall("expanse_sync_blob_map_compact", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_compare_exchange = downcall("expanse_sync_blob_map_compare_exchange", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_INT, ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_compare_exchange_meta = downcall("expanse_sync_blob_map_compare_exchange_meta", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_BOOLEAN, ValueLayout.JAVA_INT, ValueLayout.JAVA_BOOLEAN, ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_get_or_insert = downcall("expanse_sync_blob_map_get_or_insert", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_reader_new = downcall("expanse_sync_blob_map_reader_new", FunctionDescriptor.of(ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_reader_free = downcall("expanse_sync_blob_map_reader_free", FunctionDescriptor.ofVoid(ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_reader_get_into = downcall("expanse_sync_blob_map_reader_get_into", FunctionDescriptor.of(ValueLayout.JAVA_INT, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_reader_get_meta = downcall("expanse_sync_blob_map_reader_get_meta", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG, ValueLayout.ADDRESS));
        MH_expanse_sync_blob_map_reader_contains = downcall("expanse_sync_blob_map_reader_contains", FunctionDescriptor.of(ValueLayout.JAVA_BOOLEAN, ValueLayout.ADDRESS, ValueLayout.JAVA_LONG));
    }

    private static MethodHandle downcall(String name, FunctionDescriptor desc) {
        MemorySegment symbol = LOOKUP.find(name)
                .orElseThrow(() -> new UnsatisfiedLinkError("Native symbol not found in libexpanse: " + name));
        return LINKER.downcallHandle(symbol, desc);
    }

    private ExpanseNative() {}
}
