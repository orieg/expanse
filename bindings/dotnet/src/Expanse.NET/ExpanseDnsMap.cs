using System;
using System.Collections.Generic;
using Expanse.Native;

namespace Expanse;

/// <summary>
/// Outcome of <see cref="ExpanseDnsMap.TryInsert(ReadOnlySpan{byte}, ulong, out ulong)"/>, one per
/// <c>expanse_dns_insert_status</c> value in <c>expanse.h</c>.
/// </summary>
public enum ExpanseDnsInsertStatus
{
    /// <summary>The name was absent and is now stored.</summary>
    Inserted = 0,
    /// <summary>The name was present; its value was replaced and written to <c>oldValue</c>.</summary>
    Replaced = 1,
    /// <summary>Empty slice or missing root label. Nothing stored.</summary>
    Truncated = 2,
    /// <summary>A label length octet exceeded 63. Nothing stored.</summary>
    BadLabel = 3,
    /// <summary>Wire name exceeded 255 octets. Nothing stored.</summary>
    TooLong = 4,
    /// <summary>Invalid handle or unreadable argument. Nothing stored.</summary>
    Invalid = 5,
}

/// <summary>
/// Off-heap canonical-ordered map from uncompressed DNS wire names to <c>ulong</c> values
/// (<c>expanse_dnsmap_*</c>).
/// </summary>
/// <remarks>
/// Names must be absolute, uncompressed DNS wire names ending at the zero-length root label
/// (RFC 1035 section 3.1), at most <see cref="WireNameMax"/> octets with labels of at most
/// <see cref="LabelMax"/> octets. ASCII letters are folded so lookups ignore case, and names
/// are ordered canonically (RFC 4034 section 6.1).
/// </remarks>
public sealed class ExpanseDnsMap : IDisposable
{
    /// <summary>Maximum length in octets of an uncompressed DNS wire name, root label included.</summary>
    public const int WireNameMax = 255;

    /// <summary>Maximum length in octets of a single DNS label.</summary>
    public const int LabelMax = 63;

    private readonly SafeExpanseDnsMapHandle _handle;
    private bool _disposed;

    /// <summary>
    /// Closest stored ancestor returned by <see cref="ClosestEncloser(ReadOnlySpan{byte})"/>.
    /// </summary>
    /// <param name="Offset">Byte offset in the queried wire name where the ancestor starts (<c>0</c> is an exact match).</param>
    /// <param name="Value">64-bit value stored under the ancestor.</param>
    public sealed record Encloser(int Offset, ulong Value);

    /// <summary>
    /// Canonical lower-cased DNS wire name and value returned by <see cref="PredecessorName(ReadOnlySpan{byte})"/>.
    /// </summary>
    /// <param name="Name">Lower-cased wire name (a fresh array owned by the entry).</param>
    /// <param name="Value">64-bit value.</param>
    public sealed record Entry(byte[] Name, ulong Value);

    /// <summary>
    /// Creates a new empty off-heap <see cref="ExpanseDnsMap"/>.
    /// </summary>
    public ExpanseDnsMap()
    {
        _handle = NativeMethods.expanse_dnsmap_new();
        if (_handle.IsInvalid)
        {
            throw new OutOfMemoryException("Failed to allocate native expanse_dnsmap_t");
        }
    }

    /// <summary>
    /// Gets the underlying native <see cref="SafeExpanseDnsMapHandle"/>.
    /// </summary>
    public SafeExpanseDnsMapHandle Handle
    {
        get
        {
            ThrowIfDisposed();
            return _handle;
        }
    }

    private void ThrowIfDisposed()
    {
        ObjectDisposedException.ThrowIf(_disposed || _handle.IsInvalid || _handle.IsClosed, this);
    }

    private static ArgumentException InvalidWireNameException(ExpanseDnsInsertStatus status) =>
        status switch
        {
            ExpanseDnsInsertStatus.Truncated => new ArgumentException("Invalid DNS wire name: empty or missing root label.", "name"),
            ExpanseDnsInsertStatus.BadLabel => new ArgumentException("Invalid DNS wire name: label length octet above 63.", "name"),
            ExpanseDnsInsertStatus.TooLong => new ArgumentException("Invalid DNS wire name: exceeds 255 octets.", "name"),
            _ => new ArgumentException($"Invalid DNS wire name (status {status}).", "name"),
        };

    /// <summary>
    /// Gets or sets the value associated with the specified uncompressed DNS wire name.
    /// </summary>
    public ulong this[ReadOnlySpan<byte> name]
    {
        get
        {
            if (TryGet(name, out ulong value))
            {
                return value;
            }
            throw new KeyNotFoundException("Name was not found in ExpanseDnsMap.");
        }
        set => Set(name, value);
    }

    /// <summary>
    /// Gets or sets the value associated with the specified uncompressed DNS wire name array.
    /// </summary>
    public ulong this[byte[] name]
    {
        get
        {
            ArgumentNullException.ThrowIfNull(name);
            return this[name.AsSpan()];
        }
        set
        {
            ArgumentNullException.ThrowIfNull(name);
            this[name.AsSpan()] = value;
        }
    }

    /// <summary>
    /// Attempts to store <paramref name="value"/> under <paramref name="name"/> without throwing on malformed wire names.
    /// </summary>
    public unsafe ExpanseDnsInsertStatus TryInsert(ReadOnlySpan<byte> name, ulong value, out ulong oldValue)
    {
        ThrowIfDisposed();
        oldValue = 0;
        int rc;
        if (name.IsEmpty)
        {
            rc = NativeMethods.expanse_dnsmap_insert(_handle, null, 0, value, out oldValue);
        }
        else
        {
            fixed (byte* pName = name)
            {
                rc = NativeMethods.expanse_dnsmap_insert(_handle, pName, (nuint)name.Length, value, out oldValue);
            }
        }
        return Enum.IsDefined(typeof(ExpanseDnsInsertStatus), rc)
            ? (ExpanseDnsInsertStatus)rc
            : ExpanseDnsInsertStatus.Invalid;
    }

    /// <summary>
    /// Stores <paramref name="value"/> under <paramref name="name"/>, throwing <see cref="ArgumentException"/> if <paramref name="name"/> is not a valid wire name.
    /// </summary>
    public void Set(ReadOnlySpan<byte> name, ulong value)
    {
        _ = Insert(name, value, out _);
    }

    /// <summary>
    /// Stores <paramref name="value"/> under a byte-array wire name.
    /// </summary>
    public void Set(byte[] name, ulong value)
    {
        ArgumentNullException.ThrowIfNull(name);
        Set(name.AsSpan(), value);
    }

    /// <summary>
    /// Stores <paramref name="value"/> under <paramref name="name"/>, returning <c>true</c> if newly inserted or <c>false</c> if replaced.
    /// </summary>
    /// <exception cref="ArgumentException">Thrown when <paramref name="name"/> is not an uncompressed DNS wire name.</exception>
    public bool Insert(ReadOnlySpan<byte> name, ulong value, out ulong oldValue)
    {
        ExpanseDnsInsertStatus status = TryInsert(name, value, out oldValue);
        return status switch
        {
            ExpanseDnsInsertStatus.Inserted => true,
            ExpanseDnsInsertStatus.Replaced => false,
            _ => throw InvalidWireNameException(status),
        };
    }

    /// <summary>
    /// Stores <paramref name="value"/> under a byte-array wire name, returning <c>true</c> if newly inserted or <c>false</c> if replaced.
    /// </summary>
    public bool Insert(byte[] name, ulong value, out ulong oldValue)
    {
        ArgumentNullException.ThrowIfNull(name);
        return Insert(name.AsSpan(), value, out oldValue);
    }

    /// <summary>
    /// Attempts to retrieve the value stored under <paramref name="name"/>. Non-wire byte spans return <c>false</c>.
    /// </summary>
    public unsafe bool TryGet(ReadOnlySpan<byte> name, out ulong value)
    {
        ThrowIfDisposed();
        if (name.IsEmpty)
        {
            return NativeMethods.expanse_dnsmap_get(_handle, null, 0, out value);
        }
        fixed (byte* pName = name)
        {
            return NativeMethods.expanse_dnsmap_get(_handle, pName, (nuint)name.Length, out value);
        }
    }

    /// <summary>
    /// Attempts to retrieve the value stored under a byte-array wire name.
    /// </summary>
    public bool TryGet(byte[] name, out ulong value)
    {
        ArgumentNullException.ThrowIfNull(name);
        return TryGet(name.AsSpan(), out value);
    }

    /// <summary>
    /// Checks whether <paramref name="name"/> is stored in the map.
    /// </summary>
    public unsafe bool ContainsKey(ReadOnlySpan<byte> name)
    {
        ThrowIfDisposed();
        if (name.IsEmpty)
        {
            return NativeMethods.expanse_dnsmap_get(_handle, null, 0, IntPtr.Zero);
        }
        fixed (byte* pName = name)
        {
            return NativeMethods.expanse_dnsmap_get(_handle, pName, (nuint)name.Length, IntPtr.Zero);
        }
    }

    /// <summary>
    /// Checks whether a byte-array wire name is stored in the map.
    /// </summary>
    public bool ContainsKey(byte[] name)
    {
        ArgumentNullException.ThrowIfNull(name);
        return ContainsKey(name.AsSpan());
    }

    /// <summary>
    /// Removes <paramref name="name"/> from the map.
    /// </summary>
    public unsafe bool Remove(ReadOnlySpan<byte> name)
    {
        ThrowIfDisposed();
        if (name.IsEmpty)
        {
            return NativeMethods.expanse_dnsmap_remove(_handle, null, 0, IntPtr.Zero);
        }
        fixed (byte* pName = name)
        {
            return NativeMethods.expanse_dnsmap_remove(_handle, pName, (nuint)name.Length, IntPtr.Zero);
        }
    }

    /// <summary>
    /// Removes a byte-array wire name from the map.
    /// </summary>
    public bool Remove(byte[] name)
    {
        ArgumentNullException.ThrowIfNull(name);
        return Remove(name.AsSpan());
    }

    /// <summary>
    /// Removes <paramref name="name"/> from the map, outputting the previous value.
    /// </summary>
    public unsafe bool Remove(ReadOnlySpan<byte> name, out ulong oldValue)
    {
        ThrowIfDisposed();
        oldValue = 0;
        if (name.IsEmpty)
        {
            return NativeMethods.expanse_dnsmap_remove(_handle, null, 0, out oldValue);
        }
        fixed (byte* pName = name)
        {
            return NativeMethods.expanse_dnsmap_remove(_handle, pName, (nuint)name.Length, out oldValue);
        }
    }

    /// <summary>
    /// Removes a byte-array wire name from the map, outputting the previous value.
    /// </summary>
    public bool Remove(byte[] name, out ulong oldValue)
    {
        ArgumentNullException.ThrowIfNull(name);
        return Remove(name.AsSpan(), out oldValue);
    }

    /// <summary>
    /// Gets the number of stored names (capped at <see cref="int.MaxValue"/>).
    /// </summary>
    public int Count
    {
        get
        {
            ulong len = LongCount;
            return len > int.MaxValue ? int.MaxValue : (int)len;
        }
    }

    /// <summary>
    /// Gets the exact 64-bit count of stored names.
    /// </summary>
    public ulong LongCount
    {
        get
        {
            ThrowIfDisposed();
            return NativeMethods.expanse_dnsmap_len(_handle);
        }
    }

    /// <summary>
    /// Gets whether the map holds no names.
    /// </summary>
    public bool IsEmpty => LongCount == 0;

    /// <summary>
    /// Gets the off-heap bytes held by the map's nodes and blocks.
    /// </summary>
    public nuint MemoryUsed
    {
        get
        {
            ThrowIfDisposed();
            return NativeMethods.expanse_dnsmap_mem_used(_handle);
        }
    }

    /// <summary>
    /// Releases pages holding nothing live back to the allocator.
    /// </summary>
    public nuint ShrinkToFit()
    {
        ThrowIfDisposed();
        return NativeMethods.expanse_dnsmap_shrink_to_fit(_handle);
    }

    /// <summary>
    /// Finds the closest stored ancestor of <paramref name="name"/> (including <paramref name="name"/> itself), or <c>null</c>.
    /// </summary>
    public unsafe Encloser? ClosestEncloser(ReadOnlySpan<byte> name)
    {
        ThrowIfDisposed();
        nuint off;
        ulong val;
        bool found;
        if (name.IsEmpty)
        {
            found = NativeMethods.expanse_dnsmap_closest_encloser(_handle, null, 0, out off, out val);
        }
        else
        {
            fixed (byte* pName = name)
            {
                found = NativeMethods.expanse_dnsmap_closest_encloser(_handle, pName, (nuint)name.Length, out off, out val);
            }
        }
        return found ? new Encloser((int)off, val) : null;
    }

    /// <summary>
    /// Finds the closest stored ancestor of a byte-array wire name, or <c>null</c>.
    /// </summary>
    public Encloser? ClosestEncloser(byte[] name)
    {
        ArgumentNullException.ThrowIfNull(name);
        return ClosestEncloser(name.AsSpan());
    }

    /// <summary>
    /// Attempts to find the value of the greatest stored name at or before <paramref name="name"/> in canonical order.
    /// </summary>
    public unsafe bool TryPredecessor(ReadOnlySpan<byte> name, out ulong value)
    {
        ThrowIfDisposed();
        if (name.IsEmpty)
        {
            return NativeMethods.expanse_dnsmap_predecessor(_handle, null, 0, out value);
        }
        fixed (byte* pName = name)
        {
            return NativeMethods.expanse_dnsmap_predecessor(_handle, pName, (nuint)name.Length, out value);
        }
    }

    /// <summary>
    /// Returns the value of the greatest stored name at or before <paramref name="name"/> in canonical order, or <c>null</c>.
    /// </summary>
    public ulong? Predecessor(ReadOnlySpan<byte> name) =>
        TryPredecessor(name, out ulong value) ? value : null;

    /// <summary>
    /// Returns the value of the greatest stored name at or before a byte-array wire name in canonical order, or <c>null</c>.
    /// </summary>
    public ulong? Predecessor(byte[] name)
    {
        ArgumentNullException.ThrowIfNull(name);
        return Predecessor(name.AsSpan());
    }

    /// <summary>
    /// Returns the greatest stored name at or before <paramref name="name"/> in canonical order (lower-cased) and its value, or <c>null</c>.
    /// </summary>
    public unsafe Entry? PredecessorName(ReadOnlySpan<byte> name)
    {
        ThrowIfDisposed();
        byte* outBuf = stackalloc byte[WireNameMax];
        nuint nameLen;
        ulong value;
        bool found;
        if (name.IsEmpty)
        {
            found = NativeMethods.expanse_dnsmap_predecessor_name(_handle, null, 0, outBuf, out nameLen, out value);
        }
        else
        {
            fixed (byte* pName = name)
            {
                found = NativeMethods.expanse_dnsmap_predecessor_name(_handle, pName, (nuint)name.Length, outBuf, out nameLen, out value);
            }
        }
        if (!found)
        {
            return null;
        }
        byte[] foundName = new ReadOnlySpan<byte>(outBuf, (int)nameLen).ToArray();
        return new Entry(foundName, value);
    }

    /// <summary>
    /// Returns the greatest stored name at or before a byte-array wire name in canonical order (lower-cased) and its value, or <c>null</c>.
    /// </summary>
    public Entry? PredecessorName(byte[] name)
    {
        ArgumentNullException.ThrowIfNull(name);
        return PredecessorName(name.AsSpan());
    }

    /// <summary>
    /// Returns the first stored name in canonical order (lower-cased) and its value, or <c>null</c> on an empty map.
    /// With <see cref="SuccessorName(ReadOnlySpan{byte})"/> it walks the map holding only the last name seen,
    /// so the map may change between calls.
    /// </summary>
    public unsafe Entry? FirstName()
    {
        ThrowIfDisposed();
        byte* outBuf = stackalloc byte[WireNameMax];
        if (!NativeMethods.expanse_dnsmap_first_name(_handle, outBuf, out nuint nameLen, out ulong value))
        {
            return null;
        }
        byte[] foundName = new ReadOnlySpan<byte>(outBuf, (int)nameLen).ToArray();
        return new Entry(foundName, value);
    }

    /// <summary>
    /// Returns the least stored name strictly after <paramref name="name"/> in canonical order (lower-cased) and its value,
    /// or <c>null</c> when none is after it or <paramref name="name"/> is not a wire name. The name need not be stored.
    /// </summary>
    public unsafe Entry? SuccessorName(ReadOnlySpan<byte> name)
    {
        ThrowIfDisposed();
        byte* outBuf = stackalloc byte[WireNameMax];
        nuint nameLen;
        ulong value;
        bool found;
        if (name.IsEmpty)
        {
            found = NativeMethods.expanse_dnsmap_successor_name(_handle, null, 0, outBuf, out nameLen, out value);
        }
        else
        {
            fixed (byte* pName = name)
            {
                found = NativeMethods.expanse_dnsmap_successor_name(_handle, pName, (nuint)name.Length, outBuf, out nameLen, out value);
            }
        }
        if (!found)
        {
            return null;
        }
        byte[] foundName = new ReadOnlySpan<byte>(outBuf, (int)nameLen).ToArray();
        return new Entry(foundName, value);
    }

    /// <summary>
    /// Returns the least stored name strictly after a byte-array wire name in canonical order (lower-cased) and its value, or <c>null</c>.
    /// </summary>
    public Entry? SuccessorName(byte[] name)
    {
        ArgumentNullException.ThrowIfNull(name);
        return SuccessorName(name.AsSpan());
    }

    /// <summary>
    /// Removes every name and returns the map's memory; <see cref="MemoryUsed"/> reads 0 afterwards and the map takes
    /// inserts as a new one does.
    /// </summary>
    public void Clear()
    {
        ThrowIfDisposed();
        NativeMethods.expanse_dnsmap_clear(_handle);
    }

    /// <summary>
    /// Frees the unmanaged memory allocated by this DNS wire-name map.
    /// </summary>
    public void Dispose()
    {
        if (!_disposed)
        {
            _handle.Dispose();
            _disposed = true;
        }
    }
}
