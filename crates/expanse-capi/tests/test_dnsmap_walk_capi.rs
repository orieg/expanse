//! Integration tests for the `expanse_dnsmap_first_name`,
//! `expanse_dnsmap_successor_name` and `expanse_dnsmap_clear` C ABI exports.

use core::ffi::c_void;
use core::ptr::{null, null_mut};
use expanse::dnsmap::{
    expanse_dnsmap_free, expanse_dnsmap_get, expanse_dnsmap_insert, expanse_dnsmap_len,
    expanse_dnsmap_mem_used, expanse_dnsmap_new, expanse_dnsmap_remove,
    expanse_dnsmap_shrink_to_fit,
};
use expanse::dnsmap_walk::{
    expanse_dnsmap_clear, expanse_dnsmap_first_name, expanse_dnsmap_successor_name,
};
use expanse_trie::dns::{ExpanseDnsMap, WIRE_NAME_MAX};

/// Wire form of a dotted name whose labels hold no dot.
fn wire(dotted: &str) -> Vec<u8> {
    let mut w = Vec::new();
    for label in dotted.split('.').filter(|l| !l.is_empty()) {
        w.push(label.len() as u8);
        w.extend_from_slice(label.as_bytes());
    }
    w.push(0);
    w
}

fn p(name: &[u8]) -> *const c_void {
    name.as_ptr().cast()
}

/// Walks `m` through the C surface, first name then successors.
///
/// # Safety
///
/// `m` is a live handle.
unsafe fn walk(m: *const ExpanseDnsMap) -> Vec<(Vec<u8>, u64)> {
    let mut seen = Vec::new();
    let mut buf = [0u8; WIRE_NAME_MAX];
    let mut len = 0usize;
    let mut v = 0u64;
    // SAFETY: live handle per contract; `buf` is writable for WIRE_NAME_MAX bytes.
    if !unsafe { expanse_dnsmap_first_name(m, buf.as_mut_ptr(), &mut len, &mut v) } {
        return seen;
    }
    loop {
        seen.push((buf[..len].to_vec(), v));
        let cur = buf[..len].to_vec();
        // SAFETY: `cur` is a separate allocation, so it does not overlap `buf`.
        let more = unsafe {
            expanse_dnsmap_successor_name(m, p(&cur), cur.len(), buf.as_mut_ptr(), &mut len, &mut v)
        };
        if !more {
            return seen;
        }
    }
}

#[test]
fn walk_visits_every_name_in_canonical_order_in_lower_case() {
    // SAFETY: live handle, readable names, writable out-pointers.
    unsafe {
        let m = expanse_dnsmap_new();
        assert!(walk(m).is_empty());
        for (i, n) in [
            "www.example.com",
            "example.com",
            "org",
            "A.example.com",
            "z.org",
        ]
        .iter()
        .enumerate()
        {
            let w = wire(n);
            expanse_dnsmap_insert(m, p(&w), w.len(), i as u64, null_mut());
        }
        let got = walk(m);
        let want = vec![
            (wire("example.com"), 1),
            (wire("a.example.com"), 3),
            (wire("www.example.com"), 0),
            (wire("org"), 2),
            (wire("z.org"), 4),
        ];
        assert_eq!(got, want);

        // The root sorts first when it is stored.
        let root = [0u8];
        expanse_dnsmap_insert(m, p(&root), 1, 9, null_mut());
        let mut buf = [0xAAu8; WIRE_NAME_MAX];
        let (mut len, mut v) = (0usize, 0u64);
        assert!(expanse_dnsmap_first_name(
            m,
            buf.as_mut_ptr(),
            &mut len,
            &mut v
        ));
        assert_eq!((&buf[..len], v), (&root[..], 9));
        expanse_dnsmap_free(m);
    }
}

#[test]
fn successor_of_an_absent_name_and_of_the_last() {
    let apex = wire("example.com");
    let www = wire("www.example.com");
    // SAFETY: live handle, readable names, writable out-pointers.
    unsafe {
        let m = expanse_dnsmap_new();
        expanse_dnsmap_insert(m, p(&apex), apex.len(), 1, null_mut());
        expanse_dnsmap_insert(m, p(&www), www.len(), 2, null_mut());
        let mut buf = [0u8; WIRE_NAME_MAX];
        let (mut len, mut v) = (0usize, 0u64);

        // Absent, between the two: the next stored name.
        let mail = wire("MAIL.example.com");
        assert!(expanse_dnsmap_successor_name(
            m,
            p(&mail),
            mail.len(),
            buf.as_mut_ptr(),
            &mut len,
            &mut v
        ));
        assert_eq!((&buf[..len], v), (&www[..], 2));

        // Strictly after: a stored name does not return itself.
        assert!(expanse_dnsmap_successor_name(
            m,
            p(&apex),
            apex.len(),
            buf.as_mut_ptr(),
            &mut len,
            &mut v
        ));
        assert_eq!((&buf[..len], v), (&www[..], 2));

        // After the last name: false, nothing written.
        let (mut len2, mut v2) = (77usize, 77u64);
        assert!(!expanse_dnsmap_successor_name(
            m,
            p(&www),
            www.len(),
            buf.as_mut_ptr(),
            &mut len2,
            &mut v2
        ));
        assert_eq!((len2, v2), (77, 77));
        expanse_dnsmap_free(m);
    }
}

#[test]
fn invalid_arguments_return_false_and_write_nothing() {
    let apex = wire("example.com");
    // SAFETY: live or null handles, readable names, writable out-pointers.
    unsafe {
        let m = expanse_dnsmap_new();
        expanse_dnsmap_insert(m, p(&apex), apex.len(), 1, null_mut());
        let mut buf = [0u8; WIRE_NAME_MAX];
        let (mut len, mut v) = (77usize, 77u64);

        assert!(!expanse_dnsmap_first_name(
            null(),
            buf.as_mut_ptr(),
            &mut len,
            &mut v
        ));
        assert!(!expanse_dnsmap_first_name(m, null_mut(), &mut len, &mut v));
        // Null length and value outputs are allowed.
        assert!(expanse_dnsmap_first_name(
            m,
            buf.as_mut_ptr(),
            null_mut(),
            null_mut()
        ));
        assert_eq!(&buf[..apex.len()], &apex[..]);
        assert_eq!((len, v), (77, 77));

        // Not a wire name: truncated, a compression pointer, too long, empty.
        let mut long = Vec::new();
        for _ in 0..5 {
            long.push(63);
            long.extend_from_slice(&[b'a'; 63]);
        }
        long.push(0);
        let bad: [&[u8]; 4] = [b"\x03com", b"\xc0\x0c", &long, b""];
        for q in bad {
            assert!(!expanse_dnsmap_successor_name(
                m,
                p(q),
                q.len(),
                buf.as_mut_ptr(),
                &mut len,
                &mut v
            ));
        }
        assert!(!expanse_dnsmap_successor_name(
            m,
            null(),
            0,
            buf.as_mut_ptr(),
            &mut len,
            &mut v
        ));
        let root = [0u8];
        assert!(!expanse_dnsmap_successor_name(
            null(),
            p(&root),
            1,
            buf.as_mut_ptr(),
            &mut len,
            &mut v
        ));
        assert!(!expanse_dnsmap_successor_name(
            m,
            p(&root),
            1,
            null_mut(),
            &mut len,
            &mut v
        ));
        assert_eq!((len, v), (77, 77));
        // The root is a valid name: everything stored is after it.
        assert!(expanse_dnsmap_successor_name(
            m,
            p(&root),
            1,
            buf.as_mut_ptr(),
            &mut len,
            &mut v
        ));
        assert_eq!((&buf[..len], v), (&apex[..], 1));

        expanse_dnsmap_clear(null_mut());
        expanse_dnsmap_free(m);
    }
}

#[test]
fn clear_empties_the_map_and_returns_its_memory() {
    // SAFETY: live handle, readable names, writable out-pointers.
    unsafe {
        let m = expanse_dnsmap_new();
        for i in 0..2000u32 {
            let w = wire(&format!("h{i}.z{}.example.com", i % 17));
            expanse_dnsmap_insert(m, p(&w), w.len(), u64::from(i), null_mut());
        }
        assert_eq!(expanse_dnsmap_len(m), 2000);
        assert!(expanse_dnsmap_mem_used(m) > 0);
        expanse_dnsmap_clear(m);
        assert_eq!(expanse_dnsmap_len(m), 0);
        assert_eq!(expanse_dnsmap_mem_used(m), 0);
        assert_eq!(expanse_dnsmap_shrink_to_fit(m), 0);
        let w = wire("h1.z1.example.com");
        assert!(!expanse_dnsmap_get(m, p(&w), w.len(), null_mut()));
        assert!(walk(m).is_empty());

        // The handle takes inserts as a new map does.
        let org = wire("example.org");
        expanse_dnsmap_insert(m, p(&org), org.len(), 5, null_mut());
        assert_eq!(walk(m), vec![(org, 5)]);
        expanse_dnsmap_free(m);
    }
}

/// The C walk agrees with the Rust map's `for_each` on a generated zone, and a
/// walk that removes the name it holds still visits every later name.
#[test]
fn agrees_with_the_rust_map_and_survives_mutation() {
    let mut model = ExpanseDnsMap::new();
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    // SAFETY: live handle, readable names, writable out-pointers.
    unsafe {
        let m = expanse_dnsmap_new();
        for i in 0..800u64 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let n = wire(&format!("H{}.z{}.example.com", x % 500, x >> 61));
            model.insert(&n, i).unwrap();
            expanse_dnsmap_insert(m, p(&n), n.len(), i, null_mut());
        }
        let mut want = Vec::new();
        model.for_each(|n, v| want.push((n.to_vec(), v)));
        assert!(want.len() > 100);
        assert_eq!(walk(m), want);

        // Remove every name as the walk reaches it: the walk still visits all.
        let mut buf = [0u8; WIRE_NAME_MAX];
        let (mut len, mut v) = (0usize, 0u64);
        let mut visited = Vec::new();
        let mut more = expanse_dnsmap_first_name(m, buf.as_mut_ptr(), &mut len, &mut v);
        while more {
            let cur = buf[..len].to_vec();
            visited.push((cur.clone(), v));
            assert!(expanse_dnsmap_remove(m, p(&cur), cur.len(), null_mut()));
            more = expanse_dnsmap_successor_name(
                m,
                p(&cur),
                cur.len(),
                buf.as_mut_ptr(),
                &mut len,
                &mut v,
            );
        }
        assert_eq!(visited, want);
        assert_eq!(expanse_dnsmap_len(m), 0);
        expanse_dnsmap_free(m);
    }
}
