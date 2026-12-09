package io.github.orieg.expanse;

import org.junit.jupiter.api.DisplayName;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.Timeout;

import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.Optional;
import java.util.OptionalLong;

import static org.junit.jupiter.api.Assertions.*;

@Timeout(value = 30, threadMode = Timeout.ThreadMode.SEPARATE_THREAD)
class ExpanseDnsMapTest {

    private static byte[] wire(String dotted) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (String label : dotted.split("\\.")) {
            if (!label.isEmpty()) {
                byte[] b = label.getBytes(StandardCharsets.US_ASCII);
                out.write(b.length);
                out.writeBytes(b);
            }
        }
        out.write(0);
        return out.toByteArray();
    }

    @Test
    @DisplayName("Round trip and ASCII case folding")
    void roundTripAndCaseFolding() {
        try (ExpanseDnsMap zone = new ExpanseDnsMap()) {
            assertTrue(zone.isEmpty());
            assertEquals(0L, zone.size());

            byte[] apex = wire("example.com");
            byte[] www = wire("www.example.com");

            assertEquals(OptionalLong.empty(), zone.insert(apex, 1L));
            assertTrue(zone.put(www, 2L));
            assertEquals(OptionalLong.of(2L), zone.insert(wire("WWW.Example.COM"), 3L));
            assertFalse(zone.put(www, 4L));
            assertEquals(2L, zone.size());
            assertFalse(zone.isEmpty());

            assertEquals(OptionalLong.of(4L), zone.get(wire("Www.Example.Com")));
            assertTrue(zone.containsKey(apex));
            assertTrue(zone.containsKey(www));
            assertEquals(OptionalLong.empty(), zone.get(wire("mail.example.com")));

            long used = zone.memUsed();
            assertTrue(used > 0L);
            assertTrue(zone.shrinkToFit() >= 0L);
            assertEquals(used, zone.memUsed());

            assertEquals(OptionalLong.of(4L), zone.removeValue(www));
            assertEquals(OptionalLong.empty(), zone.removeValue(www));
            assertTrue(zone.remove(apex));
            assertFalse(zone.remove(apex));
            assertEquals(0L, zone.size());
        }
    }

    @Test
    @DisplayName("Rejects invalid wire names on insert and treats them as absent on reads")
    void rejectsInvalidWireNames() {
        try (ExpanseDnsMap zone = new ExpanseDnsMap()) {
            byte[] apex = wire("example.com");
            ByteArrayOutputStream tooLongOut = new ByteArrayOutputStream();
            byte[] maxLabel = new byte[63];
            Arrays.fill(maxLabel, (byte) 'a');
            for (int i = 0; i < 5; i++) {
                tooLongOut.write(63);
                tooLongOut.writeBytes(maxLabel);
            }
            tooLongOut.write(0);
            byte[][] badNames = {
                new byte[0],
                Arrays.copyOf(apex, apex.length - 1),
                new byte[] {(byte) 0xc0, 0x0c},
                tooLongOut.toByteArray()
            };

            for (byte[] bad : badNames) {
                assertThrows(IllegalArgumentException.class, () -> zone.insert(bad, 1L));
                assertThrows(IllegalArgumentException.class, () -> zone.put(bad, 1L));
                assertEquals(OptionalLong.empty(), zone.get(bad));
                assertFalse(zone.containsKey(bad));
                assertFalse(zone.remove(bad));
                assertEquals(Optional.empty(), zone.closestEncloser(bad));
                assertEquals(OptionalLong.empty(), zone.predecessor(bad));
                assertEquals(Optional.empty(), zone.predecessorName(bad));
            }
            assertEquals(0L, zone.size());
        }
    }

    @Test
    @DisplayName("Closest encloser and canonical predecessor queries")
    void closestEncloserAndPredecessor() {
        try (ExpanseDnsMap zone = new ExpanseDnsMap()) {
            byte[] apex = wire("example.com");
            byte[] www = wire("www.example.com");
            zone.put(apex, 1L);
            zone.put(www, 2L);

            byte[] deep = wire("a.b.example.com");
            Optional<ExpanseDnsMap.Encloser> enc = zone.closestEncloser(deep);
            assertTrue(enc.isPresent());
            assertEquals(4, enc.get().offset());
            assertEquals(1L, enc.get().value());
            assertArrayEquals(apex, Arrays.copyOfRange(deep, enc.get().offset(), deep.length));

            assertEquals(Optional.of(new ExpanseDnsMap.Encloser(0, 2L)), zone.closestEncloser(www));
            assertEquals(Optional.empty(), zone.closestEncloser(wire("example.org")));

            byte[] mail = wire("mail.example.com");
            assertEquals(OptionalLong.of(1L), zone.predecessor(mail));
            Optional<ExpanseDnsMap.Entry> pred = zone.predecessorName(mail);
            assertTrue(pred.isPresent());
            assertArrayEquals(apex, pred.get().name());
            assertEquals(1L, pred.get().value());

            Optional<ExpanseDnsMap.Entry> predWww = zone.predecessorName(wire("WWW.EXAMPLE.COM"));
            assertTrue(predWww.isPresent());
            assertArrayEquals(www, predWww.get().name());
            assertEquals(2L, predWww.get().value());

            assertEquals(OptionalLong.empty(), zone.predecessor(wire("com")));
            assertEquals(Optional.empty(), zone.predecessorName(wire("com")));
        }
    }

    @Test
    @DisplayName("Ordered walk with firstName / successorName, and clear")
    void orderedWalkAndClear() {
        try (ExpanseDnsMap zone = new ExpanseDnsMap()) {
            assertEquals(Optional.empty(), zone.firstName());
            String[] names = {"www.example.com", "example.com", "org", "A.example.com", "z.org"};
            for (int i = 0; i < names.length; i++) {
                zone.insert(wire(names[i]), i);
            }
            String[] wantNames = {"example.com", "a.example.com", "www.example.com", "org", "z.org"};
            long[] wantValues = {1L, 3L, 0L, 2L, 4L};

            int i = 0;
            for (Optional<ExpanseDnsMap.Entry> cur = zone.firstName(); cur.isPresent();
                    cur = zone.successorName(cur.get().name())) {
                assertTrue(i < wantNames.length, "walk visited too many names");
                assertArrayEquals(wire(wantNames[i]), cur.get().name());
                assertEquals(wantValues[i], cur.get().value());
                i++;
            }
            assertEquals(wantNames.length, i);

            Optional<ExpanseDnsMap.Entry> next = zone.successorName(wire("MAIL.example.com"));
            assertTrue(next.isPresent());
            assertArrayEquals(wire("www.example.com"), next.get().name());
            assertEquals(Optional.empty(), zone.successorName(wire("z.org")));
            for (byte[] bad : new byte[][] {new byte[0], new byte[] {3, 'c', 'o', 'm'}, new byte[] {(byte) 0xc0, 0x0c}}) {
                assertEquals(Optional.empty(), zone.successorName(bad));
            }

            // A walk that removes the name it holds still visits every later name.
            int visited = 0;
            for (Optional<ExpanseDnsMap.Entry> cur = zone.firstName(); cur.isPresent();
                    cur = zone.successorName(cur.get().name())) {
                assertTrue(zone.remove(cur.get().name()));
                visited++;
            }
            assertEquals(wantNames.length, visited);
            assertEquals(0L, zone.size());

            for (String n : names) {
                zone.insert(wire(n), 1L);
            }
            assertTrue(zone.memUsed() > 0L);
            zone.clear();
            assertEquals(0L, zone.size());
            assertEquals(0L, zone.memUsed());
            assertEquals(Optional.empty(), zone.firstName());
            zone.insert(wire("example.org"), 5L);
            assertEquals(1L, zone.size());
        }
    }
}
