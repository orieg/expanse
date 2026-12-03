//! Integration tests for the `expanse_dnsmap_*` C ABI surface.

use core::ffi::c_void;
use core::ptr::null_mut;
use expanse::dnsmap::{
    ExpanseDnsInsertStatus as Status, expanse_dnsmap_closest_encloser, expanse_dnsmap_free,
    expanse_dnsmap_get, expanse_dnsmap_insert, expanse_dnsmap_len, expanse_dnsmap_mem_used,
    expanse_dnsmap_new, expanse_dnsmap_predecessor, expanse_dnsmap_predecessor_name,
    expanse_dnsmap_remove, expanse_dnsmap_shrink_to_fit,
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

#[test]
fn point_operations_and_insert_status() {
    let apex = wire("example.com");
    let www = wire("www.example.com");
    let www_upper = wire("WWW.Example.COM");
    // SAFETY: live handle, readable names, writable out-pointers.
    unsafe {
        let m = expanse_dnsmap_new();
        assert!(!m.is_null());
        assert_eq!(expanse_dnsmap_len(m), 0);
        assert_eq!(
            expanse_dnsmap_insert(m, p(&apex), apex.len(), 1, null_mut()),
            Status::Inserted
        );
        assert_eq!(
            expanse_dnsmap_insert(m, p(&www), www.len(), 2, null_mut()),
            Status::Inserted
        );
        // Case is folded: the upper-case spelling is the same name.
        let mut old = 0u64;
        assert_eq!(
            expanse_dnsmap_insert(m, p(&www_upper), www_upper.len(), 3, &mut old),
            Status::Replaced
        );
        assert_eq!(old, 2);
        assert_eq!(expanse_dnsmap_len(m), 2);

        let mut v = 0u64;
        assert!(expanse_dnsmap_get(m, p(&www), www.len(), &mut v));
        assert_eq!(v, 3);
        // A null `value_out` is a membership test.
        assert!(expanse_dnsmap_get(m, p(&apex), apex.len(), null_mut()));
        let absent = wire("mail.example.com");
        v = 77;
        assert!(!expanse_dnsmap_get(m, p(&absent), absent.len(), &mut v));
        assert_eq!(v, 77, "a miss writes nothing");

        assert!(expanse_dnsmap_mem_used(m) > 0);
        let used = expanse_dnsmap_mem_used(m);
        let _ = expanse_dnsmap_shrink_to_fit(m);
        assert_eq!(expanse_dnsmap_mem_used(m), used);

        old = 0;
        assert!(expanse_dnsmap_remove(m, p(&www), www.len(), &mut old));
        assert_eq!(old, 3);
        assert!(!expanse_dnsmap_remove(m, p(&www), www.len(), &mut old));
        assert_eq!(expanse_dnsmap_len(m), 1);
        expanse_dnsmap_free(m);
    }
}

#[test]
fn malformed_names_are_refused_by_status() {
    let apex = wire("example.com");
    let mut too_long = Vec::new();
    for _ in 0..5 {
        too_long.push(63);
        too_long.extend_from_slice(&[b'a'; 63]);
    }
    too_long.push(0);
    assert!(too_long.len() > WIRE_NAME_MAX);
    // A compression pointer is a length octet above 63.
    let pointer = [0xC0u8, 0x0C];
    // SAFETY: live handle, readable names.
    unsafe {
        let m = expanse_dnsmap_new();
        // No root label at the end.
        assert_eq!(
            expanse_dnsmap_insert(m, p(&apex), apex.len() - 1, 1, null_mut()),
            Status::Truncated
        );
        // The empty byte string, by null pointer and by zero length.
        assert_eq!(
            expanse_dnsmap_insert(m, core::ptr::null(), 0, 1, null_mut()),
            Status::Truncated
        );
        assert_eq!(
            expanse_dnsmap_insert(m, p(&pointer), pointer.len(), 1, null_mut()),
            Status::BadLabel
        );
        assert_eq!(
            expanse_dnsmap_insert(m, p(&too_long), too_long.len(), 1, null_mut()),
            Status::TooLong
        );
        // A null pointer with a length is unreadable.
        assert_eq!(
            expanse_dnsmap_insert(m, core::ptr::null(), 4, 1, null_mut()),
            Status::Invalid
        );
        assert_eq!(expanse_dnsmap_len(m), 0, "no refused name is stored");

        // Lookups treat the same byte strings as absent names.
        assert!(!expanse_dnsmap_get(
            m,
            p(&pointer),
            pointer.len(),
            null_mut()
        ));
        assert!(!expanse_dnsmap_remove(
            m,
            p(&apex),
            apex.len() - 1,
            null_mut()
        ));
        assert!(!expanse_dnsmap_predecessor(
            m,
            p(&too_long),
            too_long.len(),
            null_mut()
        ));
        expanse_dnsmap_free(m);
    }
}

#[test]
fn closest_encloser_and_predecessor() {
    let apex = wire("example.com");
    let www = wire("www.example.com");
    let deep = wire("a.b.example.com");
    let mail = wire("mail.example.com");
    let other = wire("example.org");
    // SAFETY: live handle, readable names, writable out-pointers, and a
    // `name_out` of `WIRE_NAME_MAX` bytes.
    unsafe {
        let m = expanse_dnsmap_new();
        expanse_dnsmap_insert(m, p(&apex), apex.len(), 1, null_mut());
        expanse_dnsmap_insert(m, p(&www), www.len(), 2, null_mut());

        let (mut off, mut v) = (usize::MAX, 0u64);
        assert!(expanse_dnsmap_closest_encloser(
            m,
            p(&deep),
            deep.len(),
            &mut off,
            &mut v
        ));
        // a.b.example.com: "\x01a\x01b" is four octets.
        assert_eq!((off, v), (4, 1));
        assert_eq!(&deep[off..], &apex[..]);
        assert!(expanse_dnsmap_closest_encloser(
            m,
            p(&www),
            www.len(),
            &mut off,
            &mut v
        ));
        assert_eq!((off, v), (0, 2), "an exact match encloses itself");
        off = 9;
        assert!(!expanse_dnsmap_closest_encloser(
            m,
            p(&other),
            other.len(),
            &mut off,
            &mut v
        ));
        assert_eq!(off, 9, "a miss writes nothing");
        // Null out-pointers are accepted.
        assert!(expanse_dnsmap_closest_encloser(
            m,
            p(&deep),
            deep.len(),
            null_mut(),
            null_mut()
        ));

        // mail.example.com sorts after example.com and before www.example.com.
        v = 0;
        assert!(expanse_dnsmap_predecessor(m, p(&mail), mail.len(), &mut v));
        assert_eq!(v, 1);

        let mut out = [0xAAu8; WIRE_NAME_MAX];
        let mut out_len = 0usize;
        let upper = wire("WWW.EXAMPLE.COM");
        assert!(expanse_dnsmap_predecessor_name(
            m,
            p(&upper),
            upper.len(),
            out.as_mut_ptr(),
            &mut out_len,
            &mut v
        ));
        // The stored name comes back in lower case.
        assert_eq!((&out[..out_len], v), (&www[..], 2));
        // Nothing sorts at or before a name below every stored one.
        let first = wire("com");
        out_len = 5;
        assert!(!expanse_dnsmap_predecessor_name(
            m,
            p(&first),
            first.len(),
            out.as_mut_ptr(),
            &mut out_len,
            &mut v
        ));
        assert_eq!(out_len, 5, "a miss writes nothing");
        // A null `name_out` is refused, not written through.
        assert!(!expanse_dnsmap_predecessor_name(
            m,
            p(&mail),
            mail.len(),
            null_mut(),
            &mut out_len,
            &mut v
        ));
        expanse_dnsmap_free(m);
    }
}

#[test]
fn null_handles_are_inert() {
    let apex = wire("example.com");
    let none: *mut ExpanseDnsMap = null_mut();
    // SAFETY: every entry point accepts a null handle.
    unsafe {
        expanse_dnsmap_free(none);
        assert_eq!(expanse_dnsmap_len(none), 0);
        assert_eq!(expanse_dnsmap_mem_used(none), 0);
        assert_eq!(expanse_dnsmap_shrink_to_fit(none), 0);
        assert_eq!(
            expanse_dnsmap_insert(none, p(&apex), apex.len(), 1, null_mut()),
            Status::Invalid
        );
        assert!(!expanse_dnsmap_get(none, p(&apex), apex.len(), null_mut()));
        assert!(!expanse_dnsmap_remove(
            none,
            p(&apex),
            apex.len(),
            null_mut()
        ));
        assert!(!expanse_dnsmap_closest_encloser(
            none,
            p(&apex),
            apex.len(),
            null_mut(),
            null_mut()
        ));
        assert!(!expanse_dnsmap_predecessor(
            none,
            p(&apex),
            apex.len(),
            null_mut()
        ));
        let mut out = [0u8; WIRE_NAME_MAX];
        assert!(!expanse_dnsmap_predecessor_name(
            none,
            p(&apex),
            apex.len(),
            out.as_mut_ptr(),
            null_mut(),
            null_mut()
        ));
    }
}

/// The C surface agrees with the Rust map on a generated zone.
#[test]
fn agrees_with_the_rust_map() {
    let mut model = ExpanseDnsMap::new();
    let mut names = Vec::new();
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    for i in 0..600u64 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let host = format!("h{}", x % 400);
        let zone = format!("z{}", x >> 60);
        names.push(wire(&format!("{host}.{zone}.example.com")));
        if i % 3 == 0 {
            names.push(wire(&format!("{zone}.example.com")));
        }
    }
    // SAFETY: live handle, readable names, writable out-pointers.
    unsafe {
        let m = expanse_dnsmap_new();
        for (i, n) in names.iter().enumerate() {
            let want = model.insert(n, i as u64).unwrap();
            let mut old = u64::MAX;
            let st = expanse_dnsmap_insert(m, p(n), n.len(), i as u64, &mut old);
            match want {
                None => assert_eq!(st, Status::Inserted),
                Some(w) => assert_eq!((st, old), (Status::Replaced, w)),
            }
        }
        assert_eq!(expanse_dnsmap_len(m), model.len());
        assert_eq!(expanse_dnsmap_mem_used(m), model.mem_used());

        for n in &names {
            // A name below each stored one, which is mostly absent.
            let mut probe = vec![1, b'q'];
            probe.extend_from_slice(n);
            for q in [n, &probe] {
                let mut v = 0u64;
                let got = expanse_dnsmap_get(m, p(q), q.len(), &mut v).then_some(v);
                assert_eq!(got, model.get(q));

                let got = expanse_dnsmap_predecessor(m, p(q), q.len(), &mut v).then_some(v);
                assert_eq!(got, model.predecessor(q));

                let mut off = 0usize;
                let got = expanse_dnsmap_closest_encloser(m, p(q), q.len(), &mut off, &mut v)
                    .then_some((off, v));
                assert_eq!(got, model.closest_encloser(q));

                let (mut out, mut want_out) = ([0u8; WIRE_NAME_MAX], [0u8; WIRE_NAME_MAX]);
                let mut out_len = 0usize;
                let got = expanse_dnsmap_predecessor_name(
                    m,
                    p(q),
                    q.len(),
                    out.as_mut_ptr(),
                    &mut out_len,
                    &mut v,
                )
                .then_some((out_len, v));
                let want = model.predecessor_name(q, &mut want_out);
                assert_eq!(got, want);
                if let Some((len, _)) = want {
                    assert_eq!(out[..len], want_out[..len]);
                }
            }
        }
        expanse_dnsmap_free(m);
    }
}
