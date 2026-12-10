package io.github.orieg.expanse;

import io.github.orieg.expanse.internal.ExpanseNative;
import java.lang.foreign.Arena;
import java.lang.foreign.MemorySegment;
import java.lang.foreign.ValueLayout;
import java.util.Objects;
import java.util.Optional;
import java.util.OptionalLong;

/**
 * Off-heap canonical-ordered map from uncompressed DNS wire names to 64-bit values
 * ({@code expanse_dnsmap_*}).
 * <p>
 * Names are passed as {@code byte[]} (or {@link MemorySegment}) holding an absolute, uncompressed
 * DNS wire name ending at the zero-length root label (RFC 1035 section 3.1), at most
 * {@link #WIRE_NAME_MAX} octets with labels of at most {@link #LABEL_MAX} octets. ASCII letters
 * are folded so lookups ignore case, and names are ordered canonically (RFC 4034 section 6.1).
 */
public final class ExpanseDnsMap implements AutoCloseable {

    /** Maximum length in octets of an uncompressed DNS wire name, root label included. */
    public static final int WIRE_NAME_MAX = 255;

    /** Maximum length in octets of a single DNS label. */
    public static final int LABEL_MAX = 63;

    // expanse_dns_insert_status values (include/expanse.h).
    private static final int INSERT_INSERTED = 0;
    private static final int INSERT_REPLACED = 1;
    private static final int INSERT_TRUNCATED = 2;
    private static final int INSERT_BAD_LABEL = 3;
    private static final int INSERT_TOO_LONG = 4;

    private static final ThreadLocal<MemorySegment> SCRATCH =
            ThreadLocal.withInitial(() -> Arena.ofAuto().allocate(ValueLayout.JAVA_LONG, 2));

    private MemorySegment handle;
    private boolean closed = false;

    /**
     * Closest stored ancestor returned by {@link #closestEncloser(byte[])}.
     *
     * @param offset byte offset in the queried wire name where the ancestor begins (0 is an exact match)
     * @param value 64-bit value associated with the ancestor
     */
    public record Encloser(int offset, long value) {}

    /**
     * Canonical wire-name and value pair returned by {@link #predecessorName(byte[])}.
     *
     * @param name lower-cased wire name (a fresh byte array owned by the record)
     * @param value 64-bit value
     */
    public record Entry(byte[] name, long value) {}

    /**
     * Creates a new empty off-heap {@link ExpanseDnsMap}.
     */
    public ExpanseDnsMap() {
        try {
            this.handle = (MemorySegment) ExpanseNative.MH_expanse_dnsmap_new.invokeExact();
            if (handle.equals(MemorySegment.NULL)) {
                throw new OutOfMemoryError("Failed to allocate native expanse_dnsmap_t");
            }
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException("Failed creating ExpanseDnsMap", t);
        }
    }

    private void checkOpen() {
        if (closed || handle.equals(MemorySegment.NULL)) {
            throw new IllegalStateException("ExpanseDnsMap has been closed");
        }
    }

    private static MemorySegment nameSegment(Arena arena, byte[] name) {
        if (name.length == 0) {
            return MemorySegment.NULL;
        }
        MemorySegment seg = arena.allocate(ValueLayout.JAVA_BYTE, name.length);
        MemorySegment.copy(name, 0, seg, ValueLayout.JAVA_BYTE, 0, name.length);
        return seg;
    }

    private static IllegalArgumentException invalidWireName(int status) {
        return switch (status) {
            case INSERT_TRUNCATED -> new IllegalArgumentException(
                    "Invalid DNS wire name: empty or missing root label");
            case INSERT_BAD_LABEL -> new IllegalArgumentException(
                    "Invalid DNS wire name: label length octet above 63");
            case INSERT_TOO_LONG -> new IllegalArgumentException(
                    "Invalid DNS wire name: exceeds 255 octets");
            default -> new IllegalArgumentException(
                    "Invalid DNS wire name (status " + status + ")");
        };
    }

    /**
     * Stores {@code value} under {@code name}, returning {@code true} if newly inserted or
     * {@code false} if an existing entry was replaced.
     *
     * @param name uncompressed DNS wire name
     * @param value 64-bit value
     * @return {@code true} if newly inserted, {@code false} if replaced
     * @throws IllegalArgumentException if {@code name} is not a valid uncompressed wire name
     */
    public boolean put(byte[] name, long value) {
        return insert(name, value).isEmpty();
    }

    /**
     * Stores {@code value} under {@code name}, returning the previous value if replaced.
     *
     * @param name uncompressed DNS wire name
     * @param value 64-bit value
     * @return previous value if present, or empty if newly inserted
     * @throws IllegalArgumentException if {@code name} is not a valid uncompressed wire name
     */
    public OptionalLong insert(byte[] name, long value) {
        Objects.requireNonNull(name, "name must not be null");
        checkOpen();
        try (Arena arena = Arena.ofConfined()) {
            return insert(nameSegment(arena, name), name.length, value);
        }
    }

    /**
     * Stores {@code value} under a {@link MemorySegment} wire name, returning the previous value
     * if replaced.
     *
     * @param nameSegment raw memory segment holding the wire name
     * @param len byte length
     * @param value 64-bit value
     * @return previous value if present, or empty if newly inserted
     * @throws IllegalArgumentException if the segment is not a valid uncompressed wire name
     */
    public OptionalLong insert(MemorySegment nameSegment, long len, long value) {
        Objects.requireNonNull(nameSegment, "nameSegment must not be null");
        checkOpen();
        MemorySegment scratch = SCRATCH.get();
        try {
            int status = (int) ExpanseNative.MH_expanse_dnsmap_insert.invokeExact(
                    handle, nameSegment, len, value, scratch);
            return switch (status) {
                case INSERT_INSERTED -> OptionalLong.empty();
                case INSERT_REPLACED -> OptionalLong.of(scratch.get(ValueLayout.JAVA_LONG, 0));
                default -> throw invalidWireName(status);
            };
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Retrieves the value stored under {@code name}. Non-wire byte arrays return empty.
     *
     * @param name uncompressed DNS wire name
     * @return value if present
     */
    public OptionalLong get(byte[] name) {
        Objects.requireNonNull(name, "name must not be null");
        checkOpen();
        try (Arena arena = Arena.ofConfined()) {
            return get(nameSegment(arena, name), name.length);
        }
    }

    /**
     * Retrieves the value stored under a {@link MemorySegment} wire name.
     *
     * @param nameSegment raw memory segment
     * @param len byte length
     * @return value if present
     */
    public OptionalLong get(MemorySegment nameSegment, long len) {
        Objects.requireNonNull(nameSegment, "nameSegment must not be null");
        checkOpen();
        MemorySegment scratch = SCRATCH.get();
        try {
            boolean found = (boolean) ExpanseNative.MH_expanse_dnsmap_get.invokeExact(
                    handle, nameSegment, len, scratch);
            return found ? OptionalLong.of(scratch.get(ValueLayout.JAVA_LONG, 0)) : OptionalLong.empty();
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Checks whether {@code name} is stored in the map.
     *
     * @param name uncompressed DNS wire name
     * @return {@code true} if present
     */
    public boolean containsKey(byte[] name) {
        Objects.requireNonNull(name, "name must not be null");
        checkOpen();
        try (Arena arena = Arena.ofConfined()) {
            return containsKey(nameSegment(arena, name), name.length);
        }
    }

    /**
     * Checks whether a {@link MemorySegment} wire name is stored in the map.
     *
     * @param nameSegment raw memory segment
     * @param len byte length
     * @return {@code true} if present
     */
    public boolean containsKey(MemorySegment nameSegment, long len) {
        Objects.requireNonNull(nameSegment, "nameSegment must not be null");
        checkOpen();
        try {
            return (boolean) ExpanseNative.MH_expanse_dnsmap_get.invokeExact(
                    handle, nameSegment, len, MemorySegment.NULL);
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Removes {@code name} and returns its previous value if present.
     *
     * @param name uncompressed DNS wire name
     * @return removed value if present
     */
    public OptionalLong removeValue(byte[] name) {
        Objects.requireNonNull(name, "name must not be null");
        checkOpen();
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment scratch = SCRATCH.get();
            boolean removed = (boolean) ExpanseNative.MH_expanse_dnsmap_remove.invokeExact(
                    handle, nameSegment(arena, name), (long) name.length, scratch);
            return removed ? OptionalLong.of(scratch.get(ValueLayout.JAVA_LONG, 0)) : OptionalLong.empty();
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Removes {@code name} from the map.
     *
     * @param name uncompressed DNS wire name
     * @return {@code true} if present and removed
     */
    public boolean remove(byte[] name) {
        Objects.requireNonNull(name, "name must not be null");
        checkOpen();
        try (Arena arena = Arena.ofConfined()) {
            return remove(nameSegment(arena, name), name.length);
        }
    }

    /**
     * Removes a {@link MemorySegment} wire name from the map.
     *
     * @param nameSegment raw memory segment
     * @param len byte length
     * @return {@code true} if present and removed
     */
    public boolean remove(MemorySegment nameSegment, long len) {
        Objects.requireNonNull(nameSegment, "nameSegment must not be null");
        checkOpen();
        try {
            return (boolean) ExpanseNative.MH_expanse_dnsmap_remove.invokeExact(
                    handle, nameSegment, len, MemorySegment.NULL);
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Number of stored names in this map.
     *
     * @return entry count
     */
    public long size() {
        return len();
    }

    /**
     * Number of stored names in this map.
     *
     * @return entry count
     */
    public long len() {
        checkOpen();
        try {
            return (long) ExpanseNative.MH_expanse_dnsmap_len.invokeExact(handle);
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Checks whether the map holds no names.
     *
     * @return {@code true} if empty
     */
    public boolean isEmpty() {
        return size() == 0;
    }

    /**
     * Returns native heap bytes held by the map's nodes and blocks.
     *
     * @return byte count
     */
    public long memUsed() {
        checkOpen();
        try {
            return (long) ExpanseNative.MH_expanse_dnsmap_mem_used.invokeExact(handle);
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Releases pages holding nothing live back to the allocator.
     *
     * @return bytes released
     */
    public long shrinkToFit() {
        checkOpen();
        try {
            return (long) ExpanseNative.MH_expanse_dnsmap_shrink_to_fit.invokeExact(handle);
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Finds the closest stored ancestor of {@code name} (including {@code name} itself).
     *
     * @param name queried uncompressed wire name
     * @return {@link Encloser} with offset and value, or empty if no ancestor is stored
     */
    public Optional<Encloser> closestEncloser(byte[] name) {
        Objects.requireNonNull(name, "name must not be null");
        checkOpen();
        MemorySegment scratch = SCRATCH.get();
        MemorySegment offSlot = scratch.asSlice(0, ValueLayout.JAVA_LONG.byteSize());
        MemorySegment valSlot = scratch.asSlice(ValueLayout.JAVA_LONG.byteSize(), ValueLayout.JAVA_LONG.byteSize());
        try (Arena arena = Arena.ofConfined()) {
            boolean found = (boolean) ExpanseNative.MH_expanse_dnsmap_closest_encloser.invokeExact(
                    handle, nameSegment(arena, name), (long) name.length, offSlot, valSlot);
            if (!found) {
                return Optional.empty();
            }
            return Optional.of(new Encloser(
                    (int) offSlot.get(ValueLayout.JAVA_LONG, 0),
                    valSlot.get(ValueLayout.JAVA_LONG, 0)));
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Returns the value of the greatest stored name at or before {@code name} in canonical order.
     *
     * @param name queried uncompressed wire name
     * @return value if a predecessor exists
     */
    public OptionalLong predecessor(byte[] name) {
        Objects.requireNonNull(name, "name must not be null");
        checkOpen();
        MemorySegment scratch = SCRATCH.get();
        try (Arena arena = Arena.ofConfined()) {
            boolean found = (boolean) ExpanseNative.MH_expanse_dnsmap_predecessor.invokeExact(
                    handle, nameSegment(arena, name), (long) name.length, scratch);
            return found ? OptionalLong.of(scratch.get(ValueLayout.JAVA_LONG, 0)) : OptionalLong.empty();
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Returns the greatest stored name at or before {@code name} in canonical order (lower-cased)
     * together with its value.
     *
     * @param name queried uncompressed wire name
     * @return {@link Entry} if a predecessor exists, or empty
     */
    public Optional<Entry> predecessorName(byte[] name) {
        Objects.requireNonNull(name, "name must not be null");
        checkOpen();
        MemorySegment scratch = SCRATCH.get();
        MemorySegment lenSlot = scratch.asSlice(0, ValueLayout.JAVA_LONG.byteSize());
        MemorySegment valSlot = scratch.asSlice(ValueLayout.JAVA_LONG.byteSize(), ValueLayout.JAVA_LONG.byteSize());
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment qSeg = nameSegment(arena, name);
            MemorySegment outBuf = arena.allocate(ValueLayout.JAVA_BYTE, WIRE_NAME_MAX);
            boolean found = (boolean) ExpanseNative.MH_expanse_dnsmap_predecessor_name.invokeExact(
                    handle, qSeg, (long) name.length, outBuf, lenSlot, valSlot);
            if (!found) {
                return Optional.empty();
            }
            int n = (int) lenSlot.get(ValueLayout.JAVA_LONG, 0);
            byte[] foundName = new byte[n];
            MemorySegment.copy(outBuf, ValueLayout.JAVA_BYTE, 0, foundName, 0, n);
            return Optional.of(new Entry(foundName, valSlot.get(ValueLayout.JAVA_LONG, 0)));
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Returns the first stored name in canonical order (lower-cased) together with its value.
     * With {@link #successorName(byte[])} it walks the map holding nothing but the last name
     * seen, so the map may change between calls.
     *
     * @return {@link Entry} for the first name, or empty when the map holds none
     */
    public Optional<Entry> firstName() {
        checkOpen();
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment outBuf = arena.allocate(ValueLayout.JAVA_BYTE, WIRE_NAME_MAX);
            MemorySegment lenSlot = arena.allocate(ValueLayout.JAVA_LONG);
            MemorySegment valSlot = arena.allocate(ValueLayout.JAVA_LONG);
            boolean found = (boolean) ExpanseNative.MH_expanse_dnsmap_first_name.invokeExact(
                    handle, outBuf, lenSlot, valSlot);
            return found ? Optional.of(readEntry(outBuf, lenSlot, valSlot)) : Optional.empty();
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Returns the least stored name strictly after {@code name} in canonical order (lower-cased)
     * together with its value. {@code name} need not be stored; a byte string that is not a wire
     * name has no successor.
     *
     * @param name queried uncompressed wire name
     * @return {@link Entry} for the successor, or empty
     */
    public Optional<Entry> successorName(byte[] name) {
        Objects.requireNonNull(name, "name must not be null");
        checkOpen();
        try (Arena arena = Arena.ofConfined()) {
            MemorySegment qSeg = nameSegment(arena, name);
            MemorySegment outBuf = arena.allocate(ValueLayout.JAVA_BYTE, WIRE_NAME_MAX);
            MemorySegment lenSlot = arena.allocate(ValueLayout.JAVA_LONG);
            MemorySegment valSlot = arena.allocate(ValueLayout.JAVA_LONG);
            boolean found = (boolean) ExpanseNative.MH_expanse_dnsmap_successor_name.invokeExact(
                    handle, qSeg, (long) name.length, outBuf, lenSlot, valSlot);
            return found ? Optional.of(readEntry(outBuf, lenSlot, valSlot)) : Optional.empty();
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    /**
     * Removes every name and returns the map's memory; {@link #memUsed()} reads 0 afterwards and
     * the map takes inserts as a new one does.
     */
    public void clear() {
        checkOpen();
        try {
            ExpanseNative.MH_expanse_dnsmap_clear.invokeExact(handle);
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Throwable t) {
            throw new RuntimeException(t);
        }
    }

    private static Entry readEntry(MemorySegment outBuf, MemorySegment lenSlot, MemorySegment valSlot) {
        int n = (int) lenSlot.get(ValueLayout.JAVA_LONG, 0);
        byte[] foundName = new byte[n];
        MemorySegment.copy(outBuf, ValueLayout.JAVA_BYTE, 0, foundName, 0, n);
        return new Entry(foundName, valSlot.get(ValueLayout.JAVA_LONG, 0));
    }

    @Override
    public void close() {
        if (!closed && !handle.equals(MemorySegment.NULL)) {
            try {
                ExpanseNative.MH_expanse_dnsmap_free.invokeExact(handle);
            } catch (Throwable t) {
                throw new RuntimeException("Failed to free ExpanseDnsMap", t);
            } finally {
                handle = MemorySegment.NULL;
                closed = true;
            }
        }
    }

    @Override
    public String toString() {
        return "ExpanseDnsMap{size=" + (closed ? "closed" : size()) + "}";
    }
}
