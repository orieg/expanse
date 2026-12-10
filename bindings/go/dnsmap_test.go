package expanse

import (
	"bytes"
	"errors"
	"fmt"
	"sort"
	"strings"
	"testing"
)

func dnsWire(dotted string) []byte {
	var out []byte
	for _, label := range strings.Split(dotted, ".") {
		if len(label) > 0 {
			out = append(out, byte(len(label)))
			out = append(out, label...)
		}
	}
	out = append(out, 0)
	return out
}

func dnsCanonicalLess(a, b []byte) bool {
	labels := func(name []byte) [][]byte {
		var ls [][]byte
		for at := 0; name[at] != 0; {
			n := int(name[at])
			lbl := bytes.ToLower(name[at+1 : at+1+n])
			ls = append(ls, lbl)
			at += 1 + n
		}
		for i, j := 0, len(ls)-1; i < j; i, j = i+1, j-1 {
			ls[i], ls[j] = ls[j], ls[i]
		}
		return ls
	}
	la, lb := labels(a), labels(b)
	for i := 0; i < len(la) && i < len(lb); i++ {
		if c := bytes.Compare(la[i], lb[i]); c != 0 {
			return c < 0
		}
	}
	return len(la) < len(lb)
}

func TestDnsMapRoundTripAndCaseFolding(t *testing.T) {
	zone := NewDnsMap()
	defer zone.Free()

	if zone.Size() != 0 {
		t.Fatalf("new map size = %d, want 0", zone.Size())
	}

	apex := dnsWire("example.com")
	www := dnsWire("www.example.com")

	old, replaced, err := zone.Insert(apex, 1)
	if err != nil || replaced || old != 0 {
		t.Fatalf("Insert apex = (%d, %v, %v), want (0, false, nil)", old, replaced, err)
	}
	if err := zone.Set(www, 2); err != nil {
		t.Fatalf("Set www = %v, want nil", err)
	}
	old, replaced, err = zone.Insert(dnsWire("WWW.Example.COM"), 3)
	if err != nil || !replaced || old != 2 {
		t.Fatalf("Insert mixed-case www = (%d, %v, %v), want (2, true, nil)", old, replaced, err)
	}

	if zone.Size() != 2 {
		t.Fatalf("size = %d, want 2", zone.Size())
	}
	if v, ok := zone.Get(dnsWire("Www.Example.Com")); !ok || v != 3 {
		t.Fatalf("Get mixed-case www = (%d, %v), want (3, true)", v, ok)
	}
	if !zone.Contains(apex) || !zone.Contains(www) {
		t.Fatal("Contains returned false for stored wire names")
	}
	if _, ok := zone.Get(dnsWire("mail.example.com")); ok {
		t.Fatal("Get absent returned true")
	}

	used := zone.MemoryUsed()
	if used == 0 {
		t.Fatal("MemoryUsed = 0 on non-empty DnsMap")
	}
	_ = zone.ShrinkToFit()
	if zone.MemoryUsed() != used {
		t.Fatalf("MemoryUsed changed across ShrinkToFit: %d != %d", zone.MemoryUsed(), used)
	}

	if old, ok := zone.Remove(www); !ok || old != 3 {
		t.Fatalf("Remove www = (%d, %v), want (3, true)", old, ok)
	}
	if _, ok := zone.Remove(www); ok {
		t.Fatal("second Remove www returned true")
	}
	if !zone.Delete(apex) || zone.Delete(apex) {
		t.Fatal("Delete apex mismatch")
	}
	if zone.Size() != 0 {
		t.Fatalf("size after removals = %d, want 0", zone.Size())
	}
}

func TestDnsMapRejectsInvalidWireNames(t *testing.T) {
	zone := NewDnsMap()
	defer zone.Free()

	apex := dnsWire("example.com")
	var tooLong []byte
	for i := 0; i < 5; i++ {
		tooLong = append(tooLong, 63)
		tooLong = append(tooLong, bytes.Repeat([]byte{'a'}, 63)...)
	}
	tooLong = append(tooLong, 0)

	cases := []struct {
		name []byte
		want error
	}{
		{nil, ErrDnsTruncated},
		{[]byte{}, ErrDnsTruncated},
		{apex[:len(apex)-1], ErrDnsTruncated},
		{[]byte{0xc0, 0x0c}, ErrDnsBadLabel},
		{tooLong, ErrDnsTooLong},
	}

	for _, tc := range cases {
		err := zone.Set(tc.name, 1)
		if !errors.Is(err, ErrDnsWireName) || !errors.Is(err, tc.want) {
			t.Fatalf("Set(%x) err = %v, want %v", tc.name, err, tc.want)
		}
		if _, ok := zone.Get(tc.name); ok {
			t.Fatalf("Get(%x) = true, want false", tc.name)
		}
		if zone.Contains(tc.name) {
			t.Fatalf("Contains(%x) = true, want false", tc.name)
		}
		if _, ok := zone.Remove(tc.name); ok {
			t.Fatalf("Remove(%x) = true, want false", tc.name)
		}
		if _, _, ok := zone.ClosestEncloser(tc.name); ok {
			t.Fatalf("ClosestEncloser(%x) = true, want false", tc.name)
		}
		if _, ok := zone.Predecessor(tc.name); ok {
			t.Fatalf("Predecessor(%x) = true, want false", tc.name)
		}
		if _, _, ok := zone.PredecessorName(tc.name); ok {
			t.Fatalf("PredecessorName(%x) = true, want false", tc.name)
		}
	}
	if zone.Size() != 0 {
		t.Fatalf("size = %d after invalid inserts, want 0", zone.Size())
	}
}

func TestDnsMapClosestEncloserAndPredecessor(t *testing.T) {
	zone := NewDnsMap()
	defer zone.Free()

	apex := dnsWire("example.com")
	www := dnsWire("www.example.com")
	if err := zone.Set(apex, 1); err != nil {
		t.Fatal(err)
	}
	if err := zone.Set(www, 2); err != nil {
		t.Fatal(err)
	}

	deep := dnsWire("a.b.example.com")
	off, val, ok := zone.ClosestEncloser(deep)
	if !ok || off != 4 || val != 1 || !bytes.Equal(deep[off:], apex) {
		t.Fatalf("ClosestEncloser(deep) = (%d, %d, %v), want (4, 1, true)", off, val, ok)
	}
	if off, val, ok := zone.ClosestEncloser(www); !ok || off != 0 || val != 2 {
		t.Fatalf("ClosestEncloser(www) = (%d, %d, %v), want (0, 2, true)", off, val, ok)
	}
	if _, _, ok := zone.ClosestEncloser(dnsWire("example.org")); ok {
		t.Fatal("ClosestEncloser(example.org) returned true")
	}

	mail := dnsWire("mail.example.com")
	if v, ok := zone.Predecessor(mail); !ok || v != 1 {
		t.Fatalf("Predecessor(mail) = (%d, %v), want (1, true)", v, ok)
	}
	if name, v, ok := zone.PredecessorName(mail); !ok || !bytes.Equal(name, apex) || v != 1 {
		t.Fatalf("PredecessorName(mail) = (%x, %d, %v), want (%x, 1, true)", name, v, ok, apex)
	}
	if name, v, ok := zone.PredecessorName(dnsWire("WWW.EXAMPLE.COM")); !ok || !bytes.Equal(name, www) || v != 2 {
		t.Fatalf("PredecessorName(WWW) = (%x, %d, %v), want (%x, 2, true)", name, v, ok, www)
	}
	if _, ok := zone.Predecessor(dnsWire("com")); ok {
		t.Fatal("Predecessor(com) returned true")
	}
	if _, _, ok := zone.PredecessorName(dnsWire("com")); ok {
		t.Fatal("PredecessorName(com) returned true")
	}
}

func TestDnsMapAgreesWithSortedModel(t *testing.T) {
	zone := NewDnsMap()
	defer zone.Free()

	model := make(map[string]uint64)
	for i := uint64(0); i < 300; i++ {
		name := dnsWire(fmt.Sprintf("h%d.z%d.example.com", (i*7919)%257, i%5))
		old, replaced, err := zone.Insert(name, i)
		if err != nil {
			t.Fatal(err)
		}
		prev, had := model[string(name)]
		if replaced != had || (had && old != prev) {
			t.Fatalf("Insert(%x) = (%d, %v), want (%d, %v)", name, old, replaced, prev, had)
		}
		model[string(name)] = i
	}

	ordered := make([][]byte, 0, len(model))
	for k := range model {
		ordered = append(ordered, []byte(k))
	}
	sort.Slice(ordered, func(i, j int) bool {
		return dnsCanonicalLess(ordered[i], ordered[j])
	})

	for i := 0; i < 257; i += 3 {
		probe := dnsWire(fmt.Sprintf("q%d.z%d.example.com", i, i%5))
		wantIdx := -1
		for idx, cand := range ordered {
			if !dnsCanonicalLess(probe, cand) {
				wantIdx = idx
			}
		}
		gotName, gotVal, gotOk := zone.PredecessorName(probe)
		predVal, predOk := zone.Predecessor(probe)
		if wantIdx < 0 {
			if gotOk || predOk {
				t.Fatalf("probe %x: got present predecessor, want none", probe)
			}
			continue
		}
		wantName := ordered[wantIdx]
		wantVal := model[string(wantName)]
		if !gotOk || !predOk || !bytes.Equal(gotName, wantName) || gotVal != wantVal || predVal != wantVal {
			t.Fatalf("probe %x: got (%x, %d, %v)/(%d, %v), want (%x, %d)", probe, gotName, gotVal, gotOk, predVal, predOk, wantName, wantVal)
		}
	}
}

func TestDnsMapWalkAndClear(t *testing.T) {
	zone := NewDnsMap()
	defer zone.Free()
	if _, _, ok := zone.FirstName(); ok {
		t.Fatal("FirstName on an empty map returned true")
	}

	model := make(map[string]uint64)
	for i := uint64(0); i < 300; i++ {
		name := dnsWire(fmt.Sprintf("H%d.z%d.example.com", (i*7919)%211, i%4))
		if err := zone.Set(name, i); err != nil {
			t.Fatal(err)
		}
		model[string(bytes.ToLower(name))] = i
	}
	ordered := make([][]byte, 0, len(model))
	for k := range model {
		ordered = append(ordered, []byte(k))
	}
	sort.Slice(ordered, func(i, j int) bool {
		return dnsCanonicalLess(ordered[i], ordered[j])
	})

	var seen [][]byte
	for name, v, ok := zone.FirstName(); ok; name, v, ok = zone.SuccessorName(name) {
		if v != model[string(name)] {
			t.Fatalf("walk %x: value %d, want %d", name, v, model[string(name)])
		}
		seen = append(seen, name)
	}
	if len(seen) != len(ordered) {
		t.Fatalf("walk visited %d names, want %d", len(seen), len(ordered))
	}
	for i := range ordered {
		if !bytes.Equal(seen[i], ordered[i]) {
			t.Fatalf("walk[%d] = %x, want %x", i, seen[i], ordered[i])
		}
	}

	if name, _, ok := zone.SuccessorName(ordered[0]); !ok || !bytes.Equal(name, ordered[1]) {
		t.Fatalf("SuccessorName(first) = (%x, %v), want %x", name, ok, ordered[1])
	}
	if _, _, ok := zone.SuccessorName(ordered[len(ordered)-1]); ok {
		t.Fatal("SuccessorName(last) returned true")
	}
	for _, bad := range [][]byte{nil, {3, 'c', 'o', 'm'}, {0xc0, 0x0c}} {
		if _, _, ok := zone.SuccessorName(bad); ok {
			t.Fatalf("SuccessorName(%x) returned true", bad)
		}
	}

	// A walk that removes the name it holds still visits every later name.
	visited := 0
	for name, _, ok := zone.FirstName(); ok; name, _, ok = zone.SuccessorName(name) {
		if _, removed := zone.Remove(name); !removed {
			t.Fatalf("Remove(%x) during walk failed", name)
		}
		visited++
	}
	if visited != len(ordered) || zone.Size() != 0 {
		t.Fatalf("removing walk visited %d of %d, Size %d", visited, len(ordered), zone.Size())
	}

	for _, name := range ordered {
		if err := zone.Set(name, 1); err != nil {
			t.Fatal(err)
		}
	}
	if zone.MemoryUsed() == 0 {
		t.Fatal("MemoryUsed is 0 on a populated map")
	}
	zone.Clear()
	if zone.Size() != 0 || zone.MemoryUsed() != 0 {
		t.Fatalf("after Clear: Size %d, MemoryUsed %d", zone.Size(), zone.MemoryUsed())
	}
	if _, _, ok := zone.FirstName(); ok {
		t.Fatal("FirstName after Clear returned true")
	}
	org := dnsWire("example.org")
	if err := zone.Set(org, 5); err != nil {
		t.Fatal(err)
	}
	if name, v, ok := zone.FirstName(); !ok || !bytes.Equal(name, org) || v != 5 {
		t.Fatalf("FirstName after refill = (%x, %d, %v)", name, v, ok)
	}
}
