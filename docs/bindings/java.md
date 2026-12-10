# Expanse Java & Scala Bindings: Zero-GC Off-Heap Architecture

This document details the architecture, design, performance characteristics, and integration patterns of the **Expanse Java & Scala bindings** (`io.github.orieg:expanse-java`).

---

## 1. Executive Summary

Standard Java collections (`java.util.HashMap`, `java.util.TreeMap`, `ConcurrentHashMap`) and third-party off-heap libraries suffer from two structural bottlenecks when scaling to tens of millions of keys:

1. **JVM Heap Garbage Collection Pressure**: Every `java.lang.Long` or map entry node (`Node<K,V>`) is a heap object with 16–24 bytes of object header overhead plus pointer indirection. A map of 100 million entries requires over **4–6 GB of heap memory just for object headers**, causing frequent Stop-The-World (STW) GC pauses under G1, ParallelGC, or ZGC.
2. **JNI Crossing Overhead**: Traditional JNI wrappers require marshalling arguments across the native barrier, pinning heap buffers, acquiring thread-state locks, and preventing C2 JIT inlining.

`expanse-java` solves both bottlenecks:
- **Project Panama Foreign Function & Memory (FFM) API** (`java.lang.foreign`, Java 22+ / 21 LTS): Replaces JNI with direct native downcalls compiled to native assembly stubs that the C2 JIT compiler can inline directly into Java bytecode.
- **Pure Off-Heap Digital Trie Storage**: Nodes, branches, bitmap leaves, and values live exclusively in native memory aligned to 64-byte cache lines. Zero objects allocated on the JVM heap during lookups, inserts, and iteration.
- **Byte-Exact Memory Accounting**: Down to **0.06–0.36 bytes per key** on dense/clustered integer sets, with exact off-heap bytes reported at any time via `map.memoryUsed()`.

---

## 2. Project Panama FFM vs Legacy JNI

| Characteristic | Legacy JNI (`System.loadLibrary`) | Project Panama FFM (`java.lang.foreign`) |
|---|---|---|
| **Downcall Dispatch** | Dynamic symbol lookup table, C stub boilerplate, `JNIEnv*` passing | Direct machine code stub via `Linker.downcallHandle()` |
| **C2 JIT Inlining** | ❌ Opaque barrier; JIT cannot inline across JNI | 🟢 Native downcalls inlined directly into JIT-compiled hot loops |
| **Argument Marshalling** | JNI type conversions (`jlong`, `jobject`, `jbyteArray`) | Direct CPU registers via `ValueLayout.JAVA_LONG`, `ValueLayout.ADDRESS` |
| **Memory Management** | `ByteBuffer.allocateDirect()`, Unsafe memory addresses | Typed `MemorySegment` and scoped `Arena` (`ofConfined`, `ofShared`, `ofAuto`) |
| **Safety & Leak Prevention** | Manual pointer tracking, memory leaks on unreleased global refs | Deterministic deterministic lifecycle via `AutoCloseable` & Arena lifecycle |
| **Off-Heap Pointer Writes** | Multiple round-trip JNI calls for lookup and update | Direct 8-byte `MemorySegment` value slot pointer writes with zero traversal |

### Panama Downcall Invocations in `expanse-java`
`expanse-java` encapsulates downcall method handles in `io.github.orieg.expanse.internal.ExpanseNative`:
```java
Linker linker = Linker.nativeLinker();
SymbolLookup lookup = NativeLoader.getSymbolLookup();

// MethodHandle for expanse_map_get(map_ptr, key, &val_out) -> bool
MethodHandle MH_expanse_map_get = linker.downcallHandle(
    lookup.find("expanse_map_get").orElseThrow(),
    FunctionDescriptor.of(
        ValueLayout.JAVA_BOOLEAN, // return bool
        ValueLayout.ADDRESS,      // expanse_map_t*
        ValueLayout.JAVA_LONG,     // uint64_t key
        ValueLayout.ADDRESS       // uint64_t* value_out
    )
);
```

To eliminate even out-parameter heap allocations in Java, `ExpanseMap` and `ExpanseSet` utilize reusable per-thread scratch segments (`ThreadLocal<MemorySegment>`), enabling **100% zero-allocation lookups**.

---

## 3. Comparative Benchmarks & Off-Heap Performance

![Expanse Java Panama FFM vs java.util.HashMap Comparative Benchmarks](../assets/bench_java.svg)

### Measured Comparative Performance Matrix

The Java bindings include an automated benchmark harness ([`ExpanseBenchmark.java`](../../bindings/java/src/test/java/io/github/orieg/expanse/ExpanseBenchmark.java)) integrated with the unified orchestrator (`python3 scripts/bench_bindings.py --runtimes java`).

The suite compares `ExpanseMap` (Panama FFM downcalls to `libexpanse`) directly against standard `java.util.HashMap` across multiple key distribution shapes ($N = 10,000$):

| Key Distribution | Collection Target | Lookup Latency | Lookup Throughput | Insert Throughput | Memory Density | Provenance |
|:---|:---|---:|---:|---:|---:|:---|
| **`clustered`** | **`ExpanseMap` (Panama FFM)** | **22.5 ns** | **44.5 Mops/s** | **28.6 Mops/s** | **8.61 B / key** | *(measured: Apple Silicon M-series, commit 233899b4)* |
| | `java.util.HashMap` (baseline) | 27.1 ns | 36.9 Mops/s | 52.5 Mops/s | 86.56 B / key (approx.) | *(measured: Apple Silicon M-series, commit 233899b4)* |
| **`zipfian`** ($\theta = 0.99$) | **`ExpanseMap` (Panama FFM)** | **66.0 ns** | **15.2 Mops/s** | **3.4 Mops/s** | **3.24 B / key** | *(measured: Apple Silicon M-series, commit 233899b4)* |
| | `java.util.HashMap` (baseline) | 54.3 ns | 18.4 Mops/s | 9.9 Mops/s | 24.40 B / key (approx.) | *(measured: Apple Silicon M-series, commit 233899b4)* |
| **`sequential`** | **`ExpanseMap` (Panama FFM)** | **60.9 ns** | **16.4 Mops/s** | **23.6 Mops/s** | **8.58 B / key** | *(measured: Apple Silicon M-series, commit 233899b4)* |
| | `java.util.HashMap` (baseline) | 52.6 ns | 19.0 Mops/s | 12.4 Mops/s | 85.94 B / key (approx.) | *(measured: Apple Silicon M-series, commit 233899b4)* |
| **`random`** | **`ExpanseMap` (Panama FFM)** | **99.5 ns** | **10.1 Mops/s** | **4.2 Mops/s** | **23.89 B / key** | *(measured: Apple Silicon M-series, commit 233899b4)* |
| | `java.util.HashMap` (baseline) | 69.8 ns | 14.3 Mops/s | 11.1 Mops/s | 68.30 B / key (approx.) | *(measured: Apple Silicon M-series, commit 233899b4)* |

#### Performance & Architectural Takeaways:
1. **$10\times$ Memory Density Win on Structured Data**: On sequential and clustered integer spans, `ExpanseMap` achieves $8.6\text{ Bytes/key}$ versus $86.5\text{ Bytes/key}$ in `java.util.HashMap` (which pays for boxed `java.lang.Long` objects, node references, and open hash table array padding).
2. **$7.5\times$ Memory Reduction under Zipfian Skew**: Under power-law skew ($\theta = 0.99$), hot clustered keys compress directly into Judy bitmap leaves and immediate machine words with zero heap node allocation.
3. **Faster Clustered Queries**: Clustered point lookups are $1.21\times$ faster than `HashMap` ($22.5\text{ ns}$ vs $27.1\text{ ns}$) due to spatial cache-line locality in Expanse's 256-ary digital tree leaves.
4. **Faster Sequential Ingestion**: Sequential ordered inserts are $1.90\times$ faster than `HashMap` ($23.6\text{ Mops/s}$ vs $12.4\text{ Mops/s}$), avoiding hash collisions and dynamic bucket array resizing.

### Heap Churn & Garbage Collection Immunity *(projected: 50M keys)*

When scaling to large dataset populations, the architectural advantage transitions from cache density to complete garbage collection immunity:

| Metric | `java.util.HashMap<Long, Long>` | `java.util.TreeMap<Long, Long>` | `io.github.orieg.expanse.ExpanseMap` |
|---|---:|---:|---:|
| **JVM Heap Used** | ~3,200 MB | ~2,400 MB | **0 MB (Zero Heap)** |
| **Off-Heap Memory** | 0 MB | 0 MB | **~430 MB (Clustered) / ~835 MB (Random)** |
| **Heap Objects Allocated** | 100,000,000+ objects | 50,000,000+ objects | **1 instance (Handle Wrapper)** |
| **Young Gen GC Pauses** | Frequent (15–40 ms) | Frequent (20–60 ms) | **0 ms (Zero GC Pause)** |
| **Full GC STW Pause Time** | 450–1,200 ms | 600–1,800 ms | **0 ms (Completely Immune)** |

---

## 4. Value Slots: Zero-Traversal Off-Heap Pointer Mutation

In traditional maps, updating an existing key requires two separate tree traversals or hash lookups (`get` + `put`).

Expanse provides the **value slot contract** (`slot` / `insertSlot`):
1. `insertSlot(key)` traverses the 256-ary digital trie once, ensuring the key exists with 0 if new.
2. Returns a direct writable `MemorySegment` pointing directly to the 64-bit value in off-heap memory.
3. Subsequent in-place updates mutate the 64-bit word directly through CPU memory writes without traversing the tree again.

```java
try (ExpanseMap counterMap = new ExpanseMap()) {
    // 1. Get or create slot in one single trie walk
    MemorySegment slot = counterMap.insertSlot(42L);

    // 2. High-frequency in-place mutation (e.g. counter increment)
    for (int i = 0; i < 1_000_000; i++) {
        long current = slot.get(ValueLayout.JAVA_LONG, 0);
        slot.set(ValueLayout.JAVA_LONG, 0, current + 1);
    }

    assertEquals(1_000_000L, counterMap.get(42L).getAsLong());
}
```

---

### 4.1 Ordered Byte-Key Map (`ExpanseOrderedBytesMap`)

`ExpanseOrderedBytesMap` binds the `expanse_ordered_bytesmap_*` C surface (`include/expanse.h`): an ordered map from arbitrary byte keys to 64-bit values. The binding covers all 19 symbols of the family.

| Java | C symbol |
|---|---|
| constructor / `close()` | `_new` / `_free` |
| `put` / `insert`, `get`, `containsKey`, `remove` | `_insert`, `_get`, `_contains`, `_remove` |
| `slot`, `insertSlot` | `_slot`, `_ins_slot` |
| `size` / `len`, `memUsed`, `memHeld`, `shrinkToFit`, `clear` | `_len`, `_mem_used`, `_mem_held`, `_shrink_to_fit`, `_clear` |
| `firstEntry`, `lastEntry` | `_first`, `_last` |
| `ceilingEntry`, `higherEntry` | `_next_at_or_after`, `_next_after` |
| `floorEntry`, `lowerEntry` | `_prev_at_or_before`, `_prev_before` |

- **Order**: keys compare as unsigned bytes, lexicographically; a key sorts before any longer key it prefixes. The empty key is valid and sorts first; keys may contain `0x00` and `0xFF`.
- **Navigation buffers are caller-owned** (AGENTS.md §2.4). Each navigation call hands the native side a freshly allocated destination buffer and receives the exact key length back. On `EXPANSE_ORDERED_BYTES_NAV_BUFFER_TOO_SMALL` nothing is written, and the wrapper retries with a buffer of the reported size, so a key is never truncated and a long key is never mistaken for the end of the map. A key longer than a Java array can hold raises `IllegalStateException`.
- **Entries**: `Entry(byte[] key, long value)` carries a fresh key array per call. Record equality on the array is by reference; compare keys with `Arrays.equals`.
- **Slots** follow the same contract as the other maps: valid until the next structural mutation, and scoped to the map's lifetime so a slot read after `close()` throws `IllegalStateException`.
- `forEach` re-navigates from the previous key on each step, so it observes mutations made between steps.

### 4.2 DNS Wire-Name Map (`ExpanseDnsMap`)

`ExpanseDnsMap` binds the `expanse_dnsmap_*` C surface (`include/expanse.h`): a canonical-ordered map from uncompressed DNS wire names (RFC 1035 §3.1) to 64-bit values, covering all 14 symbols of the family.

| Java | C symbol |
|---|---|
| constructor / `close()` | `_new` / `_free` |
| `put` / `insert`, `get`, `containsKey`, `remove` / `removeValue` | `_insert`, `_get`, `_remove` |
| `size` / `len`, `memUsed`, `shrinkToFit` | `_len`, `_mem_used`, `_shrink_to_fit` |
| `closestEncloser` | `_closest_encloser` |
| `predecessor`, `predecessorName` | `_predecessor`, `_predecessor_name` |
| `firstName`, `successorName` | `_first_name`, `_successor_name` |
| `clear` | `_clear` |

- **Wire names**: keys are `byte[]` (or `MemorySegment`) holding an absolute, uncompressed wire name ending at the zero-length root label (`WIRE_NAME_MAX = 255`, `LABEL_MAX = 63`). ASCII letters are folded so lookups ignore case, and names are ordered canonically (RFC 4034 §6.1).
- **Validation on insert**: `insert` and `put` throw `IllegalArgumentException` without mutating the map when a byte array is not a valid uncompressed wire name. Reads and removals treat malformed byte arrays as absent names.
- **Caller-owned buffer on `predecessorName`** (AGENTS.md §2.4): allocates a confined 255-byte segment per call and copies the lower-cased wire name into a fresh `byte[]` inside `Entry(byte[] name, long value)`. `firstName` and `successorName` do the same, with their length and value slots in the same confined arena.
- **Stateless ordered walk**: `firstName()` then `successorName(prev.name())` until empty visits every name in canonical order; each call is a lookup from the root, so the map may change between calls.

## 5. Big Data & Streaming Integration Patterns

### 5.1 Apache Spark: Off-Heap Broadcast State & Deduplication

In distributed Spark executors, storing large deduplication sets or lookup maps in JVM heap memory causes severe executor GC thrashing and OOMs.

```scala
import io.github.orieg.expanse.ExpanseSet
import org.apache.spark.sql.functions._

// Spark Partition RDD Processing with Zero GC Churn
val processedRDD = rawRDD.mapPartitions { iterator =>
  // Allocate off-heap set per executor partition task
  val seenSet = new ExpanseSet()
  try {
    iterator.filter { record =>
      val key = record.userId
      // Fast point lookup & insert with zero heap allocation
      seenSet.add(key)
    }
  } finally {
    seenSet.close() // Free off-heap native memory deterministically
  }
}
```

### 5.2 Apache Flink: Low-Latency Streaming State & Sliding Windows

In high-throughput Flink streaming pipelines, RocksDB state backends introduce heavy serialization overhead, while JVM heap state backends cause GC pauses that break latency SLAs.

```java
import io.github.orieg.expanse.ExpanseMap;
import org.apache.flink.api.common.functions.RichFlatMapFunction;
import org.apache.flink.configuration.Configuration;
import org.apache.flink.util.Collector;

public class OffHeapStreamingJoinFunction extends RichFlatMapFunction<Event, EnrichedEvent> {
    private transient ExpanseMap offHeapState;

    @Override
    public void open(Configuration parameters) {
        // High-density off-heap associative state store
        offHeapState = new ExpanseMap();
    }

    @Override
    public void flatMap(Event event, Collector<EnrichedEvent> out) {
        long key = event.getDeviceId();
        long timestamp = event.getTimestamp();

        // O(depth) rank check: check how many events occurred in range
        long eventsInRange = offHeapState.countRange(timestamp - 3600_000L, timestamp);

        offHeapState.put(timestamp, event.getValue());
        out.collect(new EnrichedEvent(event, eventsInRange));
    }

    @Override
    public void close() {
        if (offHeapState != null) {
            offHeapState.close();
        }
    }
}
```

### 5.3 Low-Latency Financial Order Books & Market Depth

In ultra-low latency trading systems, `ExpanseMap` provides ordered price-level traversal (`ceilingEntry`, `floorEntry`, `higherKey`, `lowerKey`) and direct memory slot updates without Java memory locks.

```java
try (ExpanseMap bidBook = new ExpanseMap();
     ExpanseMap askBook = new ExpanseMap()) {

    // Insert bid price level (price in cents -> cumulative quantity)
    bidBook.put(150_25L, 500L);
    bidBook.put(150_20L, 1200L);
    bidBook.put(150_10L, 3400L);

    // Fast Best Bid lookup
    bidBook.lastEntry().ifPresent(bestBid -> {
        System.out.printf("Best Bid: $%.2f (Qty: %d)%n", bestBid.key() / 100.0, bestBid.value());
    });

    // Level-2 depth iteration
    bidBook.forEach((price, qty) -> {
        // In-order traversal from lowest to highest bid
    });
}
```

---

## 6. Multi-Core Optimistic Concurrency Control (OCC)

`SyncExpanseMap` and `SyncExpanseSet` provide thread-safe concurrent access designed for read-heavy workloads:
- **Optimistic Readers**: Readers take no lock on the common path: a read samples a version, walks, and re-validates.
- **Optimistic Lock Coupling for Writers**: A writer locks only the node it changes; after a bounded number of restarts, or for a structural change the lock-coupled path does not cover, it falls back to an exclusive section. The protocol is blocking, not lock-free: a reader spins while a writer's version bracket is open, and falls back to the writer mutex after a bounded number of retries ([README](../../README.md#multithreaded-occ-concurrency-scalability)).
- **Reader Reuse**: Create a `SyncExpanseMap.Reader` per worker thread and reuse it across requests.

```java
SyncExpanseMap concurrentMap = new SyncExpanseMap();

// Worker thread:
try (SyncExpanseMap.Reader reader = concurrentMap.reader()) {
    while (running) {
        long key = pollNextKey();
        OptionalLong val = reader.get(key);
        // ...
    }
}
```

`SyncExpanseMap` also has atomic read-modify-write (#1194), each call one linearizable step. An empty `OptionalLong` is "absent" on both sides, so every `long` stays a legal value:

- `compareExchange(key, expected, newValue)` stores `newValue` only if the key's current word is `expected` (`(empty, v)` inserts if absent, `(e, empty)` removes if equal) and returns an `Exchange(stored, observed)`; `observed` is the word the compare saw on both outcomes, so a failed call hands back the word to retry against.
- `getOrInsert(key, value)` stores `value` only if the key is absent and returns the existing value, or empty when it stored.
- `update(key, fn)` stores `fn(current)` (an empty result removes the key) and returns the replaced value. It is a loop over `compareExchange` written in Java, because the C ABI exports no callback form (`docs/COMPAT.md`, Atomic RMW row): `fn` runs again with the observed word whenever a concurrent writer wins, so it may run several times per call and must be free of side effects, and an exception thrown by `fn` propagates with the key unchanged.

```java
concurrentMap.update(7, cur -> OptionalLong.of(cur.orElse(0) + 1)); // atomic increment
```

### Shared string, bytes, ordered-bytes and blob maps (#1538)

Four more concurrent maps wrap the shared-map C handles (`expanse_sync_strmap_*`, `expanse_sync_bytesmap_*`, `expanse_sync_ordered_bytesmap_*`, `expanse_sync_blob_map_*`; contract in `include/expanse.h` and `docs/COMPAT.md`, *Shared-map C handles*). They follow `SyncExpanseMap`: any number of threads may call the map except `close()`, a `Reader` is used by one thread at a time, and closing the map closes every reader still open (a later call on such a reader throws `IllegalStateException`). No call may be in progress on a map or reader being closed.

| Class | Key | Value | Notes |
|---|---|---|---|
| `SyncExpanseStrMap` | `String` | `long` | UTF-8 keys passed as NUL-terminated C strings; a key containing `U+0000` throws `IllegalArgumentException` (use a bytes map). Ordered reads (`firstEntry`, `lastEntry`, `ceilingEntry`, `higherEntry`, `floorEntry`, `lowerEntry`) are on the `Reader` and stay optimistic. |
| `SyncExpanseBytesMap` | `byte[]` | `long` | Unordered; embedded zero bytes and the empty key are ordinary. |
| `SyncExpanseOrderedBytesMap` | `byte[]` | `long` | The same ordered reads are calls on the **map**, not on a reader, and **block writers** for the duration of each call (they take the writer mutex). Not for a hot loop beside writers. |
| `SyncExpanseBlobMap` | `long` | `byte[]` + 24-bit hot metadata | Values are copied, never borrowed. |

The three `long`-valued maps share the `SyncExpanseMap` surface: `insert`/`put`, `putAndGetOld`, `get`, `containsKey`, `remove`, `compareExchange` (returning `SyncExpanseMap.Exchange`), `getOrInsert`, `update`, `size`/`len`, `memUsed`, `memHeld`, `shrinkToFit`, and a `reader()` with `get` and `containsKey`. A walk built from repeated `higherEntry` calls is not a snapshot.

`SyncExpanseBlobMap` reads into a native scratch buffer inside a confined arena and returns a fresh `byte[]`. When the buffer proves too small the wrapper reads again with a buffer of the reported length; the retry is a new read and reports whatever a writer left in between. `compareExchange(key, Optional<Blob>, Optional<Blob>)` compares payload and metadata; `getOrInsert(key, data, hotMeta)` and `compareExchangeMeta(key, OptionalInt, OptionalInt)` return an `Exchange` / `MetaExchange` whose `status` is `OK`, `MISMATCH` (with the observed value) or a refusal (`META_OVERFLOW`, `ALLOCATION_FAILED`, `CAP_REFUSED`, `ARENA_FULL`, `NO_META_FIELD`), reported only when the comparison held. A value is stored in its slot word, without metadata, only when `hotMeta` is 0 (a payload of 7 bytes or fewer, or one the map compresses into the slot word); a payload of any length inserted with metadata keeps it, and metadata wider than 24 bits is refused at every length (#1548).

```java
try (SyncExpanseBlobMap blobs = new SyncExpanseBlobMap()) {
    blobs.insert(1, payload, /* hotMeta */ 7);
    try (SyncExpanseBlobMap.Reader r = blobs.reader()) {
        Optional<SyncExpanseBlobMap.Blob> v = r.get(1); // payload and metadata
    }
    var x = blobs.getOrInsert(2, other, 0);               // stored, or the value already present
}
```

---

## 7. Scala Language Integration

`expanse-java` works seamlessly with Scala 2.13 and Scala 3:

```scala
import io.github.orieg.expanse.{ExpanseMap, ExpanseSet}
import scala.util.Using

// Automatic resource management via Scala Using
Using.resource(new ExpanseMap()) { map =>
  map.put(100L, 1L)
  map.put(200L, 2L)
  map.put(300L, 3L)

  // Rank query
  val count = map.countRange(100L, 250L) // 2

  // Key navigation
  val next = map.higherKey(100L) // OptionalLong.of(200)
}
```

---

## 8. Artifact Coordinates, Packaging & Deployment

### Maven Central Dependency
```xml
<dependency>
    <groupId>io.github.orieg</groupId>
    <artifactId>expanse-java</artifactId>
    <version>0.20.0</version>
</dependency>
```

### Self-Contained Multi-Arch Native JAR Packaging
The Java binding is distributed as a **self-contained multi-arch JAR** (`io.github.orieg:expanse-java`). Built during the release DAG (`.github/workflows/release.yml` job `package-maven`), the package bundles precompiled, hardware-optimized shared libraries directly inside the JAR under classpath resources:
```
/native/linux-x86_64/libexpanse.so
/native/linux-aarch64/libexpanse.so
/native/darwin-aarch64/libexpanse.dylib
/native/darwin-x86_64/libexpanse.dylib
/native/windows-x86_64/expanse.dll
```

### Dynamic Extraction & Resolution Protocol
On first use, `NativeLoader` performs resolution in deterministic priority order:
1. **JVM System Property**: `-Dexpanse.library.path=/path/to/libexpanse.so` (explicit user override).
2. **Environment Variable**: `EXPANSE_LIBRARY_PATH=/path/to/libexpanse.so`.
3. **Local Dev Tree**: In-repo build artifacts under `crates/expanse-capi/target/release/`.
4. **Bundled Resource Extraction**: Extracts `/native/{classifier}/{libName}` from the classpath to an OS temporary directory and binds it to `Arena.global()`.
5. **System Library Path**: `System.loadLibrary` fallback via `java.library.path` / `LD_LIBRARY_PATH`.

### Supported Platform & CI Matrix

| OS / Architecture | Classifier | Native Binary | Validation Channel |
|---|---|---|---|
| Linux x86_64 | `linux-x86_64` | `libexpanse.so` | **Active CI** (`ubuntu-latest`) |
| Linux aarch64 | `linux-aarch64` | `libexpanse.so` | Release build (cross-compiled `aarch64-unknown-linux-gnu`) |
| macOS ARM64 | `darwin-aarch64` | `libexpanse.dylib` | **Active CI** (`macos-latest` Apple Silicon) |
| macOS x86_64 | `darwin-x86_64` | `libexpanse.dylib` | Release build (`x86_64-apple-darwin`) |
| Windows x86_64 | `windows-x86_64` | `expanse.dll` | **Active CI** (`windows-latest`) |

---

## 9. JDK Compatibility & Baseline Discipline

| JDK Baseline | Support Status | Required JVM Flags | Architectural Details |
|---|---|---|---|
| **JDK 22+** | **Primary Baseline** | `--enable-native-access=ALL-UNNAMED` | Finalized Project Panama Foreign Function & Memory (FFM) API ([JEP 454](https://openjdk.org/jeps/454)). Stable downcall handles and scoped memory segments. |
| **JDK 21 LTS** | **Source Build (Preview)** | `--enable-preview --enable-native-access=ALL-UNNAMED` | Preview FFM implementation ([JEP 442](https://openjdk.org/jeps/442)). Requires source compilation targeting `--release 21 --enable-preview`. |
| **JDK 17 LTS** | **Unsupported** | — | Contains only early incubator module (`jdk.incubator.foreign` - [JEP 412](https://openjdk.org/jeps/412)), which uses fundamentally distinct package structures and incompatible segment abstractions. |

---

## 10. Build Tool & Settings Configuration Guide

Because Project Panama FFM performs raw off-heap dereferences and native linker bindings, the JVM requires native access authorization via `--enable-native-access=ALL-UNNAMED`.

### 10.1 Maven Configuration (`pom.xml`)

#### Dependency Declaration
```xml
<dependency>
    <groupId>io.github.orieg</groupId>
    <artifactId>expanse-java</artifactId>
    <version>0.20.0</version>
</dependency>
```

#### Test Execution Configuration (`maven-surefire-plugin` / `maven-failsafe-plugin`)
Add the native access flag to your test runner:
```xml
<plugin>
    <groupId>org.apache.maven.plugins</groupId>
    <artifactId>maven-surefire-plugin</artifactId>
    <version>3.2.5</version>
    <configuration>
        <argLine>--enable-native-access=ALL-UNNAMED</argLine>
    </configuration>
</plugin>
```

#### Application Execution (`exec-maven-plugin`)
```xml
<plugin>
    <groupId>org.codehaus.mojo</groupId>
    <artifactId>exec-maven-plugin</artifactId>
    <version>3.2.0</version>
    <configuration>
        <mainClass>com.example.MyApp</mainClass>
        <arguments>
            <argument>--enable-native-access=ALL-UNNAMED</argument>
        </arguments>
    </configuration>
</plugin>
```

---

### 10.2 Gradle Configuration

#### Kotlin DSL (`build.gradle.kts`)
```kotlin
dependencies {
    implementation("io.github.orieg:expanse-java:0.20.0")
}

tasks.withType<Test> {
    jvmArgs("--enable-native-access=ALL-UNNAMED")
}

tasks.withType<JavaExec> {
    jvmArgs("--enable-native-access=ALL-UNNAMED")
}

// If using the application plugin:
application {
    applicationDefaultJvmArgs = listOf("--enable-native-access=ALL-UNNAMED")
}
```

#### Groovy DSL (`build.gradle`)
```groovy
dependencies {
    implementation 'io.github.orieg:expanse-java:0.20.0'
}

test {
    jvmArgs '--enable-native-access=ALL-UNNAMED'
}

tasks.withType(JavaExec) {
    jvmArgs '--enable-native-access=ALL-UNNAMED'
}

application {
    applicationDefaultJvmArgs = ['--enable-native-access=ALL-UNNAMED']
}
```

---

### 10.3 sbt Configuration (Scala) (`build.sbt`)

```scala
libraryDependencies += "io.github.orieg" % "expanse-java" % "0.20.0"

// Panama requires forking the JVM to pass native access authorization
fork := true

javaOptions ++= Seq(
  "--enable-native-access=ALL-UNNAMED"
)
```

---

### 10.4 Publishing & Building From Source (`~/.m2/settings.xml`)

If you are publishing custom builds or contributing to `expanse-java` releases, authenticate with the Sonatype Central Publisher Portal (`central.sonatype.com`) by placing your Publisher User Token into `~/.m2/settings.xml`:

```xml
<settings xmlns="http://maven.apache.org/SETTINGS/1.0.0"
          xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
          xsi:schemaLocation="http://maven.apache.org/SETTINGS/1.0.0
                              https://maven.apache.org/xsd/settings-1.0.0.xsd">
  <servers>
    <server>
      <id>central</id>
      <username>YOUR_SONATYPE_PORTAL_TOKEN_USERNAME</username>
      <password>YOUR_SONATYPE_PORTAL_TOKEN_PASSWORD</password>
    </server>
  </servers>
</settings>
```

Once configured, deploy to Maven Central with:
```bash
mvn deploy -f bindings/java/pom.xml -P release -DskipTests
```

---

### 10.5 Runtime Launch & Native Overrides

#### Standard Production Launch
```bash
java --enable-native-access=ALL-UNNAMED -jar my-application.jar
```

#### Custom Native Binary Override
By default, `NativeLoader` automatically extracts and loads the bundled native binary for the host OS and architecture. To override this with an external custom build:
```bash
# Via JVM System Property:
java -Dexpanse.library.path=/opt/expanse/libexpanse.so --enable-native-access=ALL-UNNAMED -jar app.jar

# Or via Environment Variable:
export EXPANSE_LIBRARY_PATH=/opt/expanse/libexpanse.so
java --enable-native-access=ALL-UNNAMED -jar app.jar
```
