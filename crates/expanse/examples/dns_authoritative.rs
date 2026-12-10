//! A small authoritative-only DNS responder built on
//! [`ExpanseDnsMap`](expanse_trie::dns::ExpanseDnsMap).
//!
//! ```text
//! cargo run --release --example dns_authoritative -- --zone zone.txt --listen 127.0.0.1:5353
//! dig @127.0.0.1 -p 5353 www.example.com A
//! ```
//!
//! Without `--zone` it serves a built-in demonstration zone for
//! `example.com`, which `--print-demo-zone` writes to standard output.
//!
//! # What it shows
//!
//! `ExpanseDnsMap` is an index from wire names to `u64` values. It holds
//! names and nothing else: this example owns the record sets in a table of
//! its own, and the value stored under each owner name is that owner's
//! position in the table. A response is assembled from three questions put
//! to the index:
//!
//! - `get`: is this exact name an owner? It folds case, so the query name is
//!   passed as received.
//! - `closest_encloser`: the closest stored ancestor of the query name. A
//!   `None` means the name is outside the zone (REFUSED). An ancestor at or
//!   below a zone cut means a referral. Otherwise it is where the search for
//!   the RFC 4592 closest encloser starts, and its `*` child is the source
//!   of wildcard synthesis.
//! - `predecessor_name`: does a name that owns no records have names below
//!   it? Such a name is an empty non-terminal: it exists, so it answers
//!   NODATA, never NXDOMAIN, and it stops wildcard synthesis from a wildcard
//!   above it. The names below `n` are exactly the stored names after `n`
//!   and at or before the greatest name that can exist below `n` in
//!   canonical order (RFC 4034 section 6.1), so `n` has descendants exactly
//!   when the predecessor of that greatest name is strictly below `n`. See
//!   `Zone::has_descendants`.
//!
//! # What it is
//!
//! A demonstration of the index, single-threaded, over UDP, for one zone in
//! class IN. It answers: an exact match; a CNAME at the owner, followed
//! inside the zone for a bounded number of steps; NODATA and NXDOMAIN with
//! the SOA in the authority section; wildcard synthesis; a referral with
//! in-zone glue and AA clear at a zone cut; REFUSED outside the zone;
//! FORMERR and NOTIMP for what it does not handle. A query's OPT record
//! (EDNS(0), RFC 6891) is read for its UDP payload size, capped at 1232
//! octets, and its version, and answered with an OPT record; every option
//! in it is ignored. A response that does not fit is cut back to its
//! question with TC set.
//!
//! # What it is not
//!
//! Not a name server to run. It has no TCP, so a truncated answer cannot be
//! retried; no DNSSEC (the DO bit is echoed, no DS, RRSIG, NSEC or NSEC3 is
//! ever produced); no EDNS option (cookies, client subnet, padding, NSID);
//! no zone transfer, NOTIFY or dynamic update; no TSIG; no DNAME; no rate
//! limiting; no additional-section processing beyond referral glue. It
//! serves a strict one-line-per-record subset of the RFC 1035 master-file
//! syntax and rejects everything else with the line number. It refuses to
//! bind an address that is not a loopback address, and it must not be
//! exposed to the Internet.
//!
//! It times nothing and prints no throughput: it is not a benchmark, and
//! `scripts/check_bench_shapes.py` lists it as an untimed example.

#![forbid(unsafe_code)]

#[cfg(not(target_pointer_width = "64"))]
fn main() {
    eprintln!("dns_authoritative: ExpanseDnsMap is built on 64-bit targets only");
}

#[cfg(target_pointer_width = "64")]
fn main() -> std::process::ExitCode {
    server::run()
}

#[cfg(target_pointer_width = "64")]
mod server {
    use expanse_trie::dns::{ExpanseDnsMap, LABEL_MAX, WIRE_NAME_MAX};
    use std::fmt;
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
    use std::process::ExitCode;

    const TYPE_A: u16 = 1;
    const TYPE_NS: u16 = 2;
    const TYPE_CNAME: u16 = 5;
    const TYPE_SOA: u16 = 6;
    const TYPE_MX: u16 = 15;
    const TYPE_TXT: u16 = 16;
    const TYPE_AAAA: u16 = 28;
    const TYPE_OPT: u16 = 41;
    const TYPE_DS: u16 = 43;
    const TYPE_ANY: u16 = 255;
    const CLASS_IN: u16 = 1;

    const RCODE_NOERROR: u16 = 0;
    const RCODE_FORMERR: u16 = 1;
    const RCODE_NXDOMAIN: u16 = 3;
    const RCODE_NOTIMP: u16 = 4;
    const RCODE_REFUSED: u16 = 5;
    /// RFC 6891 section 6.1.3: upper eight bits 1, lower four bits 0.
    const RCODE_BADVERS: u16 = 16;

    const FLAG_QR: u16 = 0x8000;
    const FLAG_OPCODE: u16 = 0x7800;
    const FLAG_AA: u16 = 0x0400;
    const FLAG_TC: u16 = 0x0200;
    const FLAG_RD: u16 = 0x0100;

    /// A DNS header: ID, flags and four counts.
    const HEADER_LEN: usize = 12;
    /// Largest UDP response to a query without an OPT record (RFC 1035 section 4.2.1).
    const PLAIN_UDP_MAX: usize = 512;
    /// Largest UDP response this responder sends, and the size its OPT record states.
    const EDNS_UDP_MAX: usize = 1232;
    /// An OPT record with no option: root owner, type, class, TTL, RDLENGTH.
    const OPT_LEN: usize = 11;
    /// CNAME steps followed inside the zone before the answer is sent as it stands.
    const CNAME_HOPS: usize = 8;
    /// Most labels in a wire name, the root label included.
    const LABELS_MAX: usize = WIRE_NAME_MAX / 2 + 1;

    /// The zone served when `--zone` is not given.
    pub const DEMO_ZONE: &str = "\
; Demonstration zone for the dns_authoritative example.
$ORIGIN example.com.
$TTL 3600
@          IN SOA   ns1 hostmaster 2026010101 7200 3600 1209600 300
@          IN NS    ns1
@          IN NS    ns2
@          IN MX    10 mail
@          IN TXT   \"v=spf1 mx -all\"
ns1        IN A     192.0.2.1
ns2        IN A     192.0.2.2
www        IN A     192.0.2.10
www        IN AAAA  2001:db8::10
mail       IN A     192.0.2.25
alias      IN CNAME www
ext        IN CNAME www.example.net.
; `wild` owns nothing and has names below it: an empty non-terminal.
*.wild     IN TXT   \"synthesized\"
host.wild  IN A     192.0.2.78
a.ent.wild IN A     192.0.2.79
; `ent` and `b.ent` are empty non-terminals too.
a.b.ent    IN A     192.0.2.99
; A zone cut, with glue for the name server that is below it.
sub        IN NS    ns.sub
sub        IN NS    ns.elsewhere.example.net.
ns.sub     IN A     192.0.2.53
";

    // ----------------------------------------------------------------- zone

    /// The records of one type at one owner. Each `rdata` is in wire form
    /// with its names uncompressed.
    struct RrSet {
        rtype: u16,
        ttl: u32,
        rdata: Vec<Vec<u8>>,
    }

    /// One owner name and what it owns.
    struct Node {
        /// The owner's wire name, in the case the zone file wrote it.
        name: Vec<u8>,
        sets: Vec<RrSet>,
        /// The zone cut this owner is at or below, as a position in
        /// `Zone::nodes`. Set for delegation points and for glue.
        cut: Option<u32>,
        /// Zone-file line that first named this owner.
        line: usize,
    }

    impl Node {
        fn set(&self, rtype: u16) -> Option<&RrSet> {
            self.sets.iter().find(|s| s.rtype == rtype)
        }
    }

    /// A loaded zone: the name index and the record table it points into.
    pub struct Zone {
        /// Owner name to position in `nodes`. Names only.
        index: ExpanseDnsMap,
        nodes: Vec<Node>,
        apex: u32,
        /// TTL of the SOA in a negative answer: the smaller of the SOA's own
        /// TTL and its MINIMUM field (RFC 2308 section 3).
        negative_ttl: u32,
    }

    /// What the index says about one name.
    enum Found<'z> {
        /// No stored name encloses it.
        OutOfZone,
        /// It is at or below this zone cut.
        Referral(&'z Node),
        /// It exists, or a wildcard stands in for it, and this owner answers.
        Owner(&'z Node),
        /// It exists and owns nothing of any type.
        NoData,
        /// It does not exist and no wildcard covers it.
        NxDomain,
    }

    /// A zone-file error and the line it is on (0: the zone as a whole).
    #[derive(Debug)]
    pub struct ZoneError {
        pub line: usize,
        pub msg: String,
    }

    impl fmt::Display for ZoneError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            if self.line == 0 {
                write!(f, "zone: {}", self.msg)
            } else {
                write!(f, "zone line {}: {}", self.line, self.msg)
            }
        }
    }

    impl Zone {
        /// Record table entry for a value read from the index. Every value
        /// in the index is a position `Zone::parse` wrote.
        fn node(&self, value: u64) -> Option<&Node> {
            self.nodes.get(usize::try_from(value).ok()?)
        }

        fn apex(&self) -> Option<&Node> {
            self.node(u64::from(self.apex))
        }

        /// Number of owner names and of records.
        pub fn counts(&self) -> (usize, usize) {
            let records = self
                .nodes
                .iter()
                .flat_map(|n| n.sets.iter())
                .map(|s| s.rdata.len())
                .sum();
            (self.nodes.len(), records)
        }

        /// Whether any stored name is strictly below `name`, which must be a
        /// wire name.
        ///
        /// Canonical order puts a name before the names below it, and those
        /// before everything else that follows it. `max_descendant` builds
        /// the greatest name that can exist below `name`; the stored names
        /// below `name` are the stored names in `(name, that greatest name]`.
        /// The greatest stored name at or before the upper end is therefore
        /// below `name` exactly when that range holds anything.
        fn has_descendants(&self, name: &[u8]) -> bool {
            let mut probe = [0u8; WIRE_NAME_MAX];
            let Some(len) = max_descendant(name, &mut probe) else {
                // No label fits in front of `name`.
                return false;
            };
            let Some(probe) = probe.get(..len) else {
                return false;
            };
            let mut found = [0u8; WIRE_NAME_MAX];
            match self.index.predecessor_name(probe, &mut found) {
                Some((len, _)) => found
                    .get(..len)
                    .is_some_and(|found| is_strictly_below(found, name)),
                None => false,
            }
        }

        /// Classifies `name`, a validated wire name, for a query of `qtype`.
        fn find(&self, name: &[u8], qtype: u16) -> Found<'_> {
            // The apex is stored, so a name has a stored ancestor exactly
            // when it is in the zone.
            let Some((stored, value)) = self.index.closest_encloser(name) else {
                return Found::OutOfZone;
            };
            let Some(node) = self.node(value) else {
                return Found::OutOfZone;
            };
            if let Some(cut) = node.cut.and_then(|c| self.node(u64::from(c))) {
                // The parent side of a cut is authoritative for the DS type
                // (RFC 4035 section 3.1.4.1) and this zone holds none.
                if stored == 0 && qtype == TYPE_DS && std::ptr::eq(cut, node) {
                    return Found::NoData;
                }
                return Found::Referral(cut);
            }
            if stored == 0 {
                return Found::Owner(node);
            }

            // `name` owns nothing. The closest stored ancestor starts at
            // `stored`; the closest encloser of RFC 4592 section 3.3.1 is
            // the closest *existing* ancestor, and an empty non-terminal
            // exists. Having descendants is inherited upward, so walk from
            // the stored ancestor toward `name` one label at a time and stop
            // at the first ancestor with nothing below it.
            let mut starts = [0u8; LABELS_MAX];
            let labels = label_starts(name, &mut starts);
            let mut encloser = stored;
            for &start in starts.get(..labels).unwrap_or(&[]).iter().rev() {
                let start = usize::from(start);
                if start >= encloser {
                    continue;
                }
                let Some(candidate) = name.get(start..) else {
                    break;
                };
                if !self.has_descendants(candidate) {
                    break;
                }
                if start == 0 {
                    // `name` itself is an empty non-terminal.
                    return Found::NoData;
                }
                encloser = start;
            }

            // The source of synthesis is the closest encloser's `*` child
            // (RFC 4592 section 3.3.1). It is at most as long as `name`,
            // which has at least one label in front of the encloser.
            let Some(tail) = name.get(encloser..) else {
                return Found::NxDomain;
            };
            let mut wild = [0u8; WIRE_NAME_MAX];
            let len = 2 + tail.len();
            let Some(buf) = wild.get_mut(..len) else {
                return Found::NxDomain;
            };
            buf[0] = 1;
            buf[1] = b'*';
            buf[2..].copy_from_slice(tail);
            let wild = &wild[..len];
            match self.index.get(wild).and_then(|v| self.node(v)) {
                Some(node) => Found::Owner(node),
                None if self.has_descendants(wild) => Found::NoData,
                None => Found::NxDomain,
            }
        }

        /// Loads a zone from the master-file subset the module docs describe.
        pub fn parse(text: &str) -> Result<Zone, ZoneError> {
            let mut index = ExpanseDnsMap::new();
            let mut nodes: Vec<Node> = Vec::new();
            let mut origin: Option<Vec<u8>> = None;
            let mut default_ttl: Option<u32> = None;

            for (i, raw) in text.lines().enumerate() {
                let line = i + 1;
                let err = |msg: String| ZoneError { line, msg };
                let toks = tokenize(raw).map_err(err)?;
                let Some(first) = toks.first() else {
                    continue;
                };
                if raw.starts_with([' ', '\t']) {
                    return Err(err(
                        "a record starts with its owner name; owner inheritance is not supported"
                            .into(),
                    ));
                }
                if !first.quoted && first.bytes.first() == Some(&b'$') {
                    let [_, arg] = toks.as_slice() else {
                        return Err(err("a directive takes exactly one argument".into()));
                    };
                    if first.bytes.eq_ignore_ascii_case(b"$ORIGIN") {
                        if arg.bytes.last() != Some(&b'.') {
                            return Err(err("$ORIGIN must be an absolute name".into()));
                        }
                        origin = Some(parse_name(arg, None).map_err(err)?);
                    } else if first.bytes.eq_ignore_ascii_case(b"$TTL") {
                        default_ttl = Some(parse_ttl(arg).map_err(err)?);
                    } else {
                        return Err(err(format!(
                            "unsupported directive {}",
                            String::from_utf8_lossy(&first.bytes)
                        )));
                    }
                    continue;
                }

                let owner = parse_name(first, origin.as_deref()).map_err(err)?;
                let mut at = 1;
                let mut ttl = None;
                let mut class_seen = false;
                // TTL and class are both optional and come in either order.
                let type_tok = loop {
                    let Some(tok) = toks.get(at) else {
                        return Err(err("record has no type".into()));
                    };
                    at += 1;
                    if tok.quoted {
                        return Err(err("expected a TTL, a class or a type".into()));
                    }
                    if !class_seen && tok.bytes.eq_ignore_ascii_case(b"IN") {
                        class_seen = true;
                    } else if ttl.is_none() && tok.bytes.first().is_some_and(u8::is_ascii_digit) {
                        ttl = Some(parse_ttl(tok).map_err(err)?);
                    } else {
                        break tok;
                    }
                };
                let Some(ttl) = ttl.or(default_ttl) else {
                    return Err(err("record has no TTL and no $TTL precedes it".into()));
                };
                let rest = toks.get(at..).unwrap_or(&[]);
                let (rtype, rdata) =
                    parse_rdata(&type_tok.bytes, rest, origin.as_deref()).map_err(err)?;

                let at_node = match index.get(&owner) {
                    Some(v) => usize::try_from(v).map_err(|_| err("zone is too large".into()))?,
                    None => {
                        let at_node = nodes.len();
                        let value = u32::try_from(at_node)
                            .map_err(|_| err("zone has too many owner names".into()))?;
                        index
                            .insert(&owner, u64::from(value))
                            .map_err(|e| err(e.to_string()))?;
                        nodes.push(Node {
                            name: owner,
                            sets: Vec::new(),
                            cut: None,
                            line,
                        });
                        at_node
                    }
                };
                let Some(node) = nodes.get_mut(at_node) else {
                    return Err(err("internal: owner table and index disagree".into()));
                };
                // RFC 1034 section 3.6.2: a CNAME owner owns nothing else.
                let clash = if rtype == TYPE_CNAME {
                    node.sets.iter().any(|s| s.rtype != TYPE_CNAME)
                } else {
                    node.set(TYPE_CNAME).is_some()
                };
                if clash {
                    return Err(err(
                        "a CNAME cannot share its owner with other records".into()
                    ));
                }
                match node.sets.iter_mut().find(|s| s.rtype == rtype) {
                    None => node.sets.push(RrSet {
                        rtype,
                        ttl,
                        rdata: vec![rdata],
                    }),
                    Some(set) => {
                        if rtype == TYPE_CNAME || rtype == TYPE_SOA {
                            return Err(err("an owner holds at most one CNAME or SOA".into()));
                        }
                        // RFC 2181 section 5.2: one TTL per record set.
                        if set.ttl != ttl {
                            return Err(err(format!(
                                "TTL {ttl} differs from the record set's TTL {}",
                                set.ttl
                            )));
                        }
                        // RFC 2181 section 5: a set holds no duplicates.
                        if !set.rdata.contains(&rdata) {
                            set.rdata.push(rdata);
                        }
                    }
                }
            }

            let whole = |msg: &str| ZoneError {
                line: 0,
                msg: msg.into(),
            };
            let mut apexes = nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.set(TYPE_SOA).is_some());
            let Some((apex, apex_node)) = apexes.next() else {
                return Err(whole("no SOA record"));
            };
            if let Some((_, second)) = apexes.next() {
                return Err(ZoneError {
                    line: second.line,
                    msg: "a second SOA owner; one zone per file".into(),
                });
            }
            let origin = apex_node.name.clone();
            let soa = apex_node
                .set(TYPE_SOA)
                .ok_or_else(|| whole("no SOA record"))?;
            let minimum = soa
                .rdata
                .first()
                .and_then(|r| r.len().checked_sub(4).and_then(|at| r.get(at..)))
                .and_then(|m| <[u8; 4]>::try_from(m).ok())
                .map(u32::from_be_bytes)
                .ok_or_else(|| whole("SOA record data is malformed"))?;
            let negative_ttl = soa.ttl.min(minimum);

            // Mark every owner at or below a zone cut with the topmost cut
            // above it: an NS owner other than the apex.
            let mut cuts = Vec::with_capacity(nodes.len());
            for node in &nodes {
                if node.name != origin && !is_strictly_below(&node.name, &origin) {
                    return Err(ZoneError {
                        line: node.line,
                        msg: "owner is outside the zone the SOA record names".into(),
                    });
                }
                let mut starts = [0u8; LABELS_MAX];
                let labels = label_starts(&node.name, &mut starts);
                let mut cut = None;
                for &start in starts.get(..labels).unwrap_or(&[]) {
                    let Some(ancestor) = node.name.get(usize::from(start)..) else {
                        break;
                    };
                    if ancestor.len() <= origin.len() {
                        break;
                    }
                    if let Some(v) = index.get(ancestor)
                        && let Some(n) = usize::try_from(v).ok().and_then(|v| nodes.get(v))
                        && n.set(TYPE_NS).is_some()
                    {
                        // Longer ancestors come first; keep the shortest.
                        cut = u32::try_from(v).ok();
                    }
                }
                cuts.push(cut);
            }
            for (node, cut) in nodes.iter_mut().zip(cuts) {
                node.cut = cut;
            }

            Ok(Zone {
                index,
                nodes,
                apex: u32::try_from(apex).map_err(|_| whole("zone is too large"))?,
                negative_ttl,
            })
        }
    }

    /// One whitespace-separated field of a zone-file line.
    struct Tok {
        bytes: Vec<u8>,
        /// Written between double quotes.
        quoted: bool,
    }

    fn is_blank(b: u8) -> bool {
        matches!(b, b' ' | b'\t' | b'\r')
    }

    /// Splits one line into fields. A `;` outside quotes starts a comment.
    /// Escapes (`\X`, `\DDD`) are read inside quoted strings only.
    fn tokenize(line: &str) -> Result<Vec<Tok>, String> {
        let b = line.as_bytes();
        let mut toks = Vec::new();
        let mut i = 0;
        while let Some(&c) = b.get(i) {
            if is_blank(c) {
                i += 1;
                continue;
            }
            if c == b';' {
                break;
            }
            if c == b'"' {
                i += 1;
                let mut text = Vec::new();
                loop {
                    let Some(&c) = b.get(i) else {
                        return Err("unterminated quoted string".into());
                    };
                    i += 1;
                    match c {
                        b'"' => break,
                        b'\\' => {
                            let Some(&e) = b.get(i) else {
                                return Err("unterminated escape".into());
                            };
                            if e.is_ascii_digit() {
                                let value = b
                                    .get(i..i + 3)
                                    .filter(|d| d.iter().all(u8::is_ascii_digit))
                                    .map(|d| {
                                        d.iter().fold(0u32, |v, d| v * 10 + u32::from(d - b'0'))
                                    })
                                    .and_then(|v| u8::try_from(v).ok())
                                    .ok_or("a decimal escape is three digits, at most \\255")?;
                                text.push(value);
                                i += 3;
                            } else {
                                text.push(e);
                                i += 1;
                            }
                        }
                        _ => text.push(c),
                    }
                }
                if b.get(i).is_some_and(|&n| !is_blank(n) && n != b';') {
                    return Err("text directly after a closing quote".into());
                }
                toks.push(Tok {
                    bytes: text,
                    quoted: true,
                });
                continue;
            }
            let start = i;
            while let Some(&c) = b.get(i) {
                if is_blank(c) || c == b';' {
                    break;
                }
                match c {
                    b'(' | b')' => {
                        return Err("records spanning lines with ( ) are not supported".into());
                    }
                    b'\\' => return Err("escapes are supported inside quoted strings only".into()),
                    b'"' => return Err("a quote inside an unquoted field".into()),
                    _ => i += 1,
                }
            }
            toks.push(Tok {
                bytes: b.get(start..i).unwrap_or(&[]).to_vec(),
                quoted: false,
            });
        }
        Ok(toks)
    }

    /// A zone-file name as a wire name: absolute when it ends with a dot,
    /// otherwise relative to `origin`; `@` is the origin.
    fn parse_name(tok: &Tok, origin: Option<&[u8]>) -> Result<Vec<u8>, String> {
        if tok.quoted {
            return Err("a quoted string where a name is expected".into());
        }
        let text = tok.bytes.as_slice();
        let need_origin = || origin.ok_or_else(|| "relative name with no $ORIGIN".to_string());
        if text == b"@" {
            return Ok(need_origin()?.to_vec());
        }
        if text == b"." {
            return Ok(vec![0]);
        }
        let (labels, absolute) = match text.strip_suffix(b".") {
            Some(labels) => (labels, true),
            None => (text, false),
        };
        let mut wire = Vec::with_capacity(text.len() + 2);
        for label in labels.split(|&b| b == b'.') {
            if label.is_empty() {
                return Err("empty label in a name".into());
            }
            let len = u8::try_from(label.len())
                .ok()
                .filter(|&n| usize::from(n) <= LABEL_MAX)
                .ok_or("label longer than 63 octets")?;
            wire.push(len);
            wire.extend_from_slice(label);
        }
        if absolute {
            wire.push(0);
        } else {
            wire.extend_from_slice(need_origin()?);
        }
        if wire.len() > WIRE_NAME_MAX {
            return Err("name longer than 255 octets".into());
        }
        Ok(wire)
    }

    fn parse_u32(tok: &Tok) -> Result<u32, String> {
        if tok.quoted || tok.bytes.is_empty() || !tok.bytes.iter().all(u8::is_ascii_digit) {
            return Err("expected a decimal number".into());
        }
        std::str::from_utf8(&tok.bytes)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| "number does not fit in 32 bits".to_string())
    }

    /// A TTL in seconds, without unit suffixes (RFC 2181 section 8 range).
    fn parse_ttl(tok: &Tok) -> Result<u32, String> {
        parse_u32(tok)
            .ok()
            .filter(|&t| t <= 0x7FFF_FFFF)
            .ok_or_else(|| "a TTL is a decimal number of seconds, at most 2147483647".to_string())
    }

    /// The type code and wire-form record data of one record.
    fn parse_rdata(
        rtype: &[u8],
        toks: &[Tok],
        origin: Option<&[u8]>,
    ) -> Result<(u16, Vec<u8>), String> {
        let text = |tok: &Tok| -> Result<String, String> {
            if tok.quoted {
                return Err("a quoted string where an address is expected".into());
            }
            String::from_utf8(tok.bytes.clone()).map_err(|_| "address is not ASCII".to_string())
        };
        let upper = rtype.to_ascii_uppercase();
        match (upper.as_slice(), toks) {
            (b"A", [addr]) => {
                let addr: Ipv4Addr = text(addr)?.parse().map_err(|_| "bad IPv4 address")?;
                Ok((TYPE_A, addr.octets().to_vec()))
            }
            (b"AAAA", [addr]) => {
                let addr: Ipv6Addr = text(addr)?.parse().map_err(|_| "bad IPv6 address")?;
                Ok((TYPE_AAAA, addr.octets().to_vec()))
            }
            (b"NS", [name]) => Ok((TYPE_NS, parse_name(name, origin)?)),
            (b"CNAME", [name]) => Ok((TYPE_CNAME, parse_name(name, origin)?)),
            (b"MX", [pref, name]) => {
                let pref =
                    u16::try_from(parse_u32(pref)?).map_err(|_| "MX preference above 65535")?;
                let mut rdata = pref.to_be_bytes().to_vec();
                rdata.extend_from_slice(&parse_name(name, origin)?);
                Ok((TYPE_MX, rdata))
            }
            (b"SOA", [mname, rname, numbers @ ..]) if numbers.len() == 5 => {
                let mut rdata = parse_name(mname, origin)?;
                rdata.extend_from_slice(&parse_name(rname, origin)?);
                for n in numbers {
                    rdata.extend_from_slice(&parse_u32(n)?.to_be_bytes());
                }
                Ok((TYPE_SOA, rdata))
            }
            (b"TXT", [_, ..]) => {
                let mut rdata = Vec::new();
                for s in toks {
                    let len = u8::try_from(s.bytes.len())
                        .map_err(|_| "a TXT string is at most 255 octets")?;
                    rdata.push(len);
                    rdata.extend_from_slice(&s.bytes);
                }
                if rdata.len() > usize::from(u16::MAX) {
                    return Err("TXT record data longer than 65535 octets".into());
                }
                Ok((TYPE_TXT, rdata))
            }
            (b"A" | b"AAAA" | b"NS" | b"CNAME" | b"MX" | b"SOA" | b"TXT", _) => Err(format!(
                "wrong number of fields for {}",
                String::from_utf8_lossy(&upper)
            )),
            _ => Err(format!(
                "unsupported class or record type {}",
                String::from_utf8_lossy(rtype)
            )),
        }
    }

    // ---------------------------------------------------------------- names

    /// Writes the offset of every label of the wire name `name` to `out`,
    /// leftmost first, the root label last, and returns how many there are.
    fn label_starts(name: &[u8], out: &mut [u8; LABELS_MAX]) -> usize {
        let mut at = 0usize;
        let mut n = 0;
        while let (Some(&len), Some(slot), Ok(start)) =
            (name.get(at), out.get_mut(n), u8::try_from(at))
        {
            *slot = start;
            n += 1;
            if len == 0 {
                break;
            }
            at += 1 + usize::from(len);
        }
        n
    }

    /// Whether the wire name `name` is a proper descendant of the wire name
    /// `ancestor`, ASCII case folded.
    fn is_strictly_below(name: &[u8], ancestor: &[u8]) -> bool {
        let Some(cut) = name.len().checked_sub(ancestor.len()).filter(|&c| c > 0) else {
            return false;
        };
        // The split must fall on a label boundary of `name`.
        let mut at = 0;
        while at < cut {
            match name.get(at) {
                Some(&len) if len != 0 => at += 1 + usize::from(len),
                _ => return false,
            }
        }
        at == cut
            && name
                .get(cut..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(ancestor))
    }

    /// Writes the greatest name that can exist below the wire name `name`
    /// in canonical order and returns its length, or `None` when no label
    /// fits in front of `name`.
    ///
    /// Canonical order compares labels from the right, so the label next to
    /// `name` decides first: it is the longest label of `0xFF` octets that
    /// fits, then the same again to its left, until the 255 octets are used.
    fn max_descendant(name: &[u8], out: &mut [u8; WIRE_NAME_MAX]) -> Option<usize> {
        let room = WIRE_NAME_MAX.checked_sub(name.len())?;
        let full = room / (LABEL_MAX + 1);
        let rest = room % (LABEL_MAX + 1);
        // A label needs its length octet and at least one octet.
        let lead = if rest >= 2 { rest } else { 0 };
        let len = lead + full * (LABEL_MAX + 1) + name.len();
        if len == name.len() {
            return None;
        }
        let buf = out.get_mut(..len)?;
        let (labels, tail) = buf.split_at_mut(len - name.len());
        labels.fill(0xFF);
        tail.copy_from_slice(name);
        if lead > 0 {
            *labels.first_mut()? = u8::try_from(lead - 1).ok()?;
        }
        let mut at = lead;
        for _ in 0..full {
            *labels.get_mut(at)? = u8::try_from(LABEL_MAX).ok()?;
            at += LABEL_MAX + 1;
        }
        Some(len)
    }

    // -------------------------------------------------------------- queries

    fn be16(pkt: &[u8], at: usize) -> Option<u16> {
        let b = pkt.get(at..at.checked_add(2)?)?;
        Some(u16::from_be_bytes([*b.first()?, *b.get(1)?]))
    }

    /// What a query's OPT record said.
    #[derive(Clone, Copy)]
    struct Edns {
        payload: u16,
        version: u8,
        dnssec_ok: bool,
    }

    /// End of the uncompressed name that starts at `HEADER_LEN`, or `None`
    /// when it is cut short, holds a compression pointer or a reserved
    /// label type, or is longer than 255 octets. A question's name is the
    /// first name in the message, so a pointer in it has nothing to point at.
    fn question_name_end(pkt: &[u8]) -> Option<usize> {
        let mut at = HEADER_LEN;
        loop {
            let len = usize::from(*pkt.get(at)?);
            at += 1;
            if len == 0 {
                return Some(at);
            }
            if len > LABEL_MAX {
                return None;
            }
            at += len;
            // The root label is still to come.
            if at + 1 - HEADER_LEN > WIRE_NAME_MAX {
                return None;
            }
        }
    }

    /// End of the possibly compressed name at `at`. Nothing is followed: a
    /// pointer ends a name, and the walk only moves forward.
    fn skip_name(pkt: &[u8], mut at: usize) -> Option<usize> {
        loop {
            let len = *pkt.get(at)?;
            if len == 0 {
                return Some(at + 1);
            }
            if len & 0xC0 == 0xC0 {
                pkt.get(at + 1)?;
                return Some(at + 2);
            }
            if usize::from(len) > LABEL_MAX {
                return None;
            }
            at += 1 + usize::from(len);
        }
    }

    /// Reads the additional section, `count` records from `at` to the end of
    /// the packet. `Ok` holds the OPT record if there is one; `Err` holds
    /// the OPT record read before the section turned out malformed.
    fn read_additional(
        pkt: &[u8],
        mut at: usize,
        count: u16,
    ) -> Result<Option<Edns>, Option<Edns>> {
        let mut edns = None;
        for _ in 0..count {
            let name = at;
            let fixed = skip_name(pkt, at).ok_or(edns)?;
            let rtype = be16(pkt, fixed).ok_or(edns)?;
            let class = be16(pkt, fixed + 2).ok_or(edns)?;
            let ttl = pkt.get(fixed + 4..fixed + 8).ok_or(edns)?;
            let rdlen = usize::from(be16(pkt, fixed + 8).ok_or(edns)?);
            let rdata = pkt.get(fixed + 10..fixed + 10 + rdlen).ok_or(edns)?;
            at = fixed + 10 + rdlen;
            // The only additional record a query to this responder may
            // carry is one OPT record, owned by the root (RFC 6891 6.1.1).
            // Anything else (TSIG, a second OPT) is a format error here.
            let root_owner = fixed == name + 1;
            if rtype != TYPE_OPT || !root_owner || edns.is_some() {
                return Err(edns);
            }
            // Options are a sequence of code, length, data. Their framing
            // is checked and their content ignored.
            let mut opt = 0;
            while opt < rdata.len() {
                let len = usize::from(be16(rdata, opt + 2).ok_or(edns)?);
                opt += 4 + len;
            }
            if opt != rdata.len() {
                return Err(edns);
            }
            edns = Some(Edns {
                payload: class,
                version: *ttl.get(1).ok_or(edns)?,
                dnssec_ok: ttl.get(2).ok_or(edns)? & 0x80 != 0,
            });
        }
        if at == pkt.len() { Ok(edns) } else { Err(edns) }
    }

    /// A response under construction in `out`.
    struct Reply<'a> {
        out: &'a mut Vec<u8>,
        /// Octets the records may fill; room for the OPT record is held back.
        limit: usize,
        /// The question's name, for compression: it sits at `HEADER_LEN`.
        qname: &'a [u8],
        /// Which offsets of `qname` start a label.
        qlabel: [bool; WIRE_NAME_MAX],
        /// Where the records start: the end of the question.
        body: usize,
        counts: [u16; 3],
        truncated: bool,
    }

    const ANSWER: usize = 0;
    const AUTHORITY: usize = 1;
    const ADDITIONAL: usize = 2;

    impl<'a> Reply<'a> {
        /// Starts a response that echoes `question`, the question section's
        /// bytes; `qname` is the name at its front.
        fn new(out: &'a mut Vec<u8>, question: &[u8], qname: &'a [u8], limit: usize) -> Self {
            out.clear();
            out.resize(HEADER_LEN, 0);
            out.extend_from_slice(question);
            let mut qlabel = [false; WIRE_NAME_MAX];
            let mut starts = [0u8; LABELS_MAX];
            let n = label_starts(qname, &mut starts);
            for &s in starts.get(..n).unwrap_or(&[]) {
                if let Some(slot) = qlabel.get_mut(usize::from(s)) {
                    *slot = true;
                }
            }
            let body = out.len();
            Reply {
                out,
                limit,
                qname,
                qlabel,
                body,
                counts: [0; 3],
                truncated: false,
            }
        }

        /// Writes `name` to `buf`, replacing the longest suffix it shares
        /// with the question's name by a pointer into the question (RFC
        /// 1035 section 4.1.4), and returns the length written. A name equal
        /// to the question's name becomes the pointer alone, so an answer's
        /// owner reads back in the case the query used.
        fn compress(&self, name: &[u8], buf: &mut [u8; WIRE_NAME_MAX]) -> usize {
            let mut at = 0;
            while let Some(&len) = name.get(at) {
                if len == 0 {
                    break;
                }
                let tail = name.get(at..).unwrap_or(&[]);
                if let Some(q) = self.qname.len().checked_sub(tail.len())
                    && self.qlabel.get(q) == Some(&true)
                    && self
                        .qname
                        .get(q..)
                        .is_some_and(|s| s.eq_ignore_ascii_case(tail))
                    && let Ok(target) = u16::try_from(HEADER_LEN + q)
                    && let Some(head) = name.get(..at)
                    && let Some(slot) = buf.get_mut(..at + 2)
                {
                    let (labels, pointer) = slot.split_at_mut(at);
                    labels.copy_from_slice(head);
                    pointer.copy_from_slice(&(0xC000 | target).to_be_bytes());
                    return at + 2;
                }
                at += 1 + usize::from(len);
            }
            // No shared suffix: the name as it is. A name longer than the
            // buffer cannot come from the zone table or a validated query.
            let len = name.len().min(buf.len());
            buf[..len].copy_from_slice(&name[..len]);
            len
        }

        /// Appends one record, or marks the response truncated and returns
        /// `false` when it does not fit.
        fn record(
            &mut self,
            section: usize,
            owner: &[u8],
            rtype: u16,
            ttl: u32,
            rdata: &[u8],
        ) -> bool {
            if self.truncated {
                return false;
            }
            let mut name = [0u8; WIRE_NAME_MAX];
            let name_len = self.compress(owner, &mut name);
            let fits = self.out.len() + name_len + 10 + rdata.len() <= self.limit;
            let (Some(name), Ok(rdlen), true) =
                (name.get(..name_len), u16::try_from(rdata.len()), fits)
            else {
                self.truncate();
                return false;
            };
            self.out.extend_from_slice(name);
            self.out.extend_from_slice(&rtype.to_be_bytes());
            self.out.extend_from_slice(&CLASS_IN.to_be_bytes());
            self.out.extend_from_slice(&ttl.to_be_bytes());
            self.out.extend_from_slice(&rdlen.to_be_bytes());
            self.out.extend_from_slice(rdata);
            if let Some(count) = self.counts.get_mut(section) {
                *count += 1;
            }
            true
        }

        /// Appends every record of `set` under `owner`.
        fn set(&mut self, section: usize, owner: &[u8], set: &RrSet) -> bool {
            set.rdata
                .iter()
                .all(|rdata| self.record(section, owner, set.rtype, set.ttl, rdata))
        }

        /// Cuts the response back to its question and sets TC. A partial
        /// record set is never sent (RFC 2181 section 9), and a referral
        /// that cannot carry its glue is truncated too (RFC 9471).
        fn truncate(&mut self) {
            self.out.truncate(self.body);
            self.counts = [0; 3];
            self.truncated = true;
        }

        /// Appends the OPT record if the query had one, then fills in the
        /// header.
        fn finish(self, id: u16, query_flags: u16, aa: bool, rcode: u16, edns: Option<Edns>) {
            let mut counts = self.counts;
            if let Some(edns) = edns {
                // The extended RCODE and flags travel in the TTL field.
                let ext = u8::try_from(rcode >> 4).unwrap_or(0);
                let flags: u16 = if edns.dnssec_ok { 0x8000 } else { 0 };
                self.out.push(0);
                self.out.extend_from_slice(&TYPE_OPT.to_be_bytes());
                self.out
                    .extend_from_slice(&u16::try_from(EDNS_UDP_MAX).unwrap_or(512).to_be_bytes());
                self.out.extend_from_slice(&[ext, 0]);
                self.out.extend_from_slice(&flags.to_be_bytes());
                self.out.extend_from_slice(&0u16.to_be_bytes());
                counts[ADDITIONAL] += 1;
            }
            // The opcode and RD are echoed; RA, AD and CD stay clear.
            let mut flags = FLAG_QR | (query_flags & (FLAG_OPCODE | FLAG_RD)) | (rcode & 0x000F);
            if aa {
                flags |= FLAG_AA;
            }
            if self.truncated {
                flags |= FLAG_TC;
            }
            let questions = u16::from(self.body > HEADER_LEN);
            let header = [
                id,
                flags,
                questions,
                counts[ANSWER],
                counts[AUTHORITY],
                counts[ADDITIONAL],
            ];
            if let Some(head) = self.out.get_mut(..HEADER_LEN) {
                for (slot, field) in head.as_chunks_mut::<2>().0.iter_mut().zip(header) {
                    *slot = field.to_be_bytes();
                }
            }
        }
    }

    /// Answers one UDP payload. Returns `false` when nothing is to be sent:
    /// the packet is shorter than a header or is itself a response. On
    /// `true`, `out` holds the response, at most `EDNS_UDP_MAX` octets.
    ///
    /// Every read of `pkt` is bounds-checked, the question's name is checked
    /// to be an uncompressed wire name of at most 255 octets before the
    /// index sees it, and nothing here allocates beyond `out`.
    pub fn handle(zone: &Zone, pkt: &[u8], out: &mut Vec<u8>) -> bool {
        out.clear();
        let (Some(id), Some(flags)) = (be16(pkt, 0), be16(pkt, 2)) else {
            return false;
        };
        let (Some(qd), Some(an), Some(ns), Some(ar)) =
            (be16(pkt, 4), be16(pkt, 6), be16(pkt, 8), be16(pkt, 10))
        else {
            return false;
        };
        // Never answer a response: two responders would answer each other.
        if flags & FLAG_QR != 0 {
            return false;
        }
        // Before the question is known to be well formed the reply carries
        // the header alone.
        let bare = |out: &mut Vec<u8>, rcode: u16| {
            Reply::new(out, &[], &[], PLAIN_UDP_MAX).finish(id, flags, false, rcode, None);
            true
        };
        if flags & FLAG_OPCODE != 0 {
            // Only QUERY: no NOTIFY, no UPDATE.
            return bare(out, RCODE_NOTIMP);
        }
        if qd != 1 || an != 0 || ns != 0 {
            return bare(out, RCODE_FORMERR);
        }
        let Some(name_end) = question_name_end(pkt) else {
            return bare(out, RCODE_FORMERR);
        };
        let (Some(qname), Some(question), Some(qtype), Some(qclass)) = (
            pkt.get(HEADER_LEN..name_end),
            pkt.get(HEADER_LEN..name_end + 4),
            be16(pkt, name_end),
            be16(pkt, name_end + 2),
        ) else {
            return bare(out, RCODE_FORMERR);
        };

        let (edns, well_formed) = match read_additional(pkt, name_end + 4, ar) {
            Ok(edns) => (edns, true),
            Err(edns) => (edns, false),
        };
        let limit = match edns {
            Some(e) => usize::from(e.payload).clamp(PLAIN_UDP_MAX, EDNS_UDP_MAX) - OPT_LEN,
            None => PLAIN_UDP_MAX,
        };
        let mut reply = Reply::new(out, question, qname, limit);
        let refuse = if !well_formed || qtype == TYPE_OPT {
            Some(RCODE_FORMERR)
        } else if edns.is_some_and(|e| e.version != 0) {
            Some(RCODE_BADVERS)
        } else if qclass != CLASS_IN {
            Some(RCODE_REFUSED)
        } else if (249..=254).contains(&qtype) {
            // TKEY, TSIG, IXFR, AXFR, MAILB, MAILA.
            Some(RCODE_NOTIMP)
        } else {
            None
        };
        if let Some(rcode) = refuse {
            reply.finish(id, flags, false, rcode, edns);
            return true;
        }

        let mut aa = true;
        let mut rcode = RCODE_NOERROR;
        let mut name = qname;
        for hop in 0..=CNAME_HOPS {
            let negative = match zone.find(name, qtype) {
                Found::OutOfZone => {
                    if hop == 0 {
                        aa = false;
                        rcode = RCODE_REFUSED;
                    }
                    break;
                }
                Found::Referral(cut) => {
                    // A CNAME chain that leaves for a delegated name ends
                    // with the chain: the resolver asks again.
                    if hop == 0 {
                        aa = false;
                        refer(zone, &mut reply, cut);
                    }
                    break;
                }
                Found::Owner(node) => {
                    if qtype == TYPE_ANY {
                        let _ = node.sets.iter().all(|set| reply.set(ANSWER, name, set));
                        break;
                    }
                    if let Some(set) = node.set(qtype) {
                        reply.set(ANSWER, name, set);
                        break;
                    }
                    if let Some(cname) = node.set(TYPE_CNAME)
                        && let Some(target) = cname.rdata.first()
                    {
                        if !reply.set(ANSWER, name, cname) {
                            break;
                        }
                        name = target.as_slice();
                        continue;
                    }
                    false
                }
                Found::NoData => false,
                Found::NxDomain => true,
            };
            // RFC 2308 section 3: the SOA goes in the authority section of
            // a negative answer. RFC 6604: the RCODE is that of the last
            // name of a CNAME chain.
            if negative {
                rcode = RCODE_NXDOMAIN;
            }
            if let Some(apex) = zone.apex()
                && let Some(soa) = apex.set(TYPE_SOA)
                && let Some(rdata) = soa.rdata.first()
            {
                reply.record(AUTHORITY, &apex.name, TYPE_SOA, zone.negative_ttl, rdata);
            }
            break;
        }
        reply.finish(id, flags, aa, rcode, edns);
        true
    }

    /// Fills in a referral: the cut's NS set as authority, and as glue the
    /// addresses the zone holds for those name servers.
    fn refer(zone: &Zone, reply: &mut Reply<'_>, cut: &Node) {
        let Some(ns) = cut.set(TYPE_NS) else {
            return;
        };
        if !reply.set(AUTHORITY, &cut.name, ns) {
            return;
        }
        for target in &ns.rdata {
            let Some(host) = zone.index.get(target).and_then(|v| zone.node(v)) else {
                continue;
            };
            for rtype in [TYPE_A, TYPE_AAAA] {
                if let Some(set) = host.set(rtype)
                    && !reply.set(ADDITIONAL, &host.name, set)
                {
                    return;
                }
            }
        }
    }

    // ------------------------------------------------------------------ run

    const USAGE: &str = "usage: dns_authoritative [--zone <file>] [--listen <loopback addr:port>]\n       \
        dns_authoritative --print-demo-zone";

    fn serve(zone_path: Option<&str>, listen: &str) -> Result<(), String> {
        let text = match zone_path {
            Some(path) => std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?,
            None => DEMO_ZONE.to_string(),
        };
        let zone = Zone::parse(&text).map_err(|e| e.to_string())?;
        let addr: SocketAddr = listen
            .parse()
            .map_err(|_| format!("{listen}: not an address:port"))?;
        if !addr.ip().is_loopback() {
            return Err(format!(
                "{addr}: not a loopback address; this example must not be reachable from a network"
            ));
        }
        let socket = UdpSocket::bind(addr).map_err(|e| format!("bind {addr}: {e}"))?;
        let (names, records) = zone.counts();
        eprintln!(
            "dns_authoritative: {names} owner names, {records} records, listening on udp/{addr}"
        );
        // One buffer for the largest UDP payload, one for the response.
        let mut pkt = vec![0u8; 65_535];
        let mut out = Vec::with_capacity(EDNS_UDP_MAX);
        loop {
            let Ok((len, peer)) = socket.recv_from(&mut pkt) else {
                continue;
            };
            if let Some(pkt) = pkt.get(..len)
                && handle(&zone, pkt, &mut out)
            {
                // A send that fails is the peer's loss; there is no retry.
                let _ = socket.send_to(&out, peer);
            }
        }
    }

    pub fn run() -> ExitCode {
        let mut zone_path = None;
        let mut listen = "127.0.0.1:5353".to_string();
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match (arg.as_str(), args.next()) {
                ("--zone", Some(path)) => zone_path = Some(path),
                ("--listen", Some(addr)) => listen = addr,
                ("--print-demo-zone", None) => {
                    print!("{DEMO_ZONE}");
                    return ExitCode::SUCCESS;
                }
                _ => {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                }
            }
        }
        match serve(zone_path.as_deref(), &listen) {
            Ok(()) => ExitCode::SUCCESS,
            Err(msg) => {
                eprintln!("dns_authoritative: {msg}");
                ExitCode::FAILURE
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const RD: u16 = FLAG_RD;

        /// Wire form of a dotted name; `.` is the root.
        fn wire(name: &str) -> Vec<u8> {
            let mut w = Vec::new();
            for label in name.split('.').filter(|l| !l.is_empty()) {
                w.push(u8::try_from(label.len()).unwrap());
                w.extend_from_slice(label.as_bytes());
            }
            w.push(0);
            w
        }

        /// A wire name of labels of `fill`, of these lengths, under `tail`.
        fn filled(lens: &[u8], fill: u8, tail: &str) -> Vec<u8> {
            let mut name = Vec::new();
            for &len in lens {
                name.push(len);
                name.extend(std::iter::repeat_n(fill, usize::from(len)));
            }
            name.extend_from_slice(&wire(tail));
            name
        }

        fn query_raw(qname: &[u8], qtype: u16, qclass: u16) -> Vec<u8> {
            let mut q = Vec::new();
            for field in [0x1234u16, RD, 1, 0, 0, 0] {
                q.extend_from_slice(&field.to_be_bytes());
            }
            q.extend_from_slice(qname);
            q.extend_from_slice(&qtype.to_be_bytes());
            q.extend_from_slice(&qclass.to_be_bytes());
            q
        }

        fn query(name: &str, qtype: u16) -> Vec<u8> {
            query_raw(&wire(name), qtype, CLASS_IN)
        }

        /// An OPT record with no option.
        fn opt(payload: u16, version: u8, flags: u16) -> Vec<u8> {
            let mut r = vec![0];
            r.extend_from_slice(&TYPE_OPT.to_be_bytes());
            r.extend_from_slice(&payload.to_be_bytes());
            r.extend_from_slice(&[0, version]);
            r.extend_from_slice(&flags.to_be_bytes());
            r.extend_from_slice(&[0, 0]);
            r
        }

        /// An OPT record holding one eight-octet option (code 10, a cookie).
        fn opt_with_option(payload: u16, flags: u16) -> Vec<u8> {
            let mut r = opt(payload, 0, flags);
            r.truncate(r.len() - 2);
            r.extend_from_slice(&[0, 12, 0, 10, 0, 8, 1, 2, 3, 4, 5, 6, 7, 8]);
            r
        }

        /// Appends one additional record and counts it in the header.
        fn with_additional(mut q: Vec<u8>, record: &[u8]) -> Vec<u8> {
            let count = u16::from_be_bytes([q[10], q[11]]) + 1;
            q[10..12].copy_from_slice(&count.to_be_bytes());
            q.extend_from_slice(record);
            q
        }

        #[derive(Debug)]
        struct Rec {
            name: String,
            rtype: u16,
            class: u16,
            ttl: u32,
            rdata: Vec<u8>,
        }

        #[derive(Debug)]
        struct Msg {
            id: u16,
            flags: u16,
            questions: Vec<(String, u16, u16)>,
            sections: [Vec<Rec>; 3],
        }

        impl Msg {
            fn rcode(&self) -> u16 {
                self.flags & 0xF
            }
            fn aa(&self) -> bool {
                self.flags & FLAG_AA != 0
            }
            fn tc(&self) -> bool {
                self.flags & FLAG_TC != 0
            }
            fn counts(&self) -> [usize; 3] {
                [
                    self.sections[0].len(),
                    self.sections[1].len(),
                    self.sections[2].len(),
                ]
            }
        }

        /// Reads the name at `*at`, following compression pointers, which
        /// must each point strictly backward. Octets are kept as they are.
        fn read_name(msg: &[u8], at: &mut usize) -> Result<String, String> {
            let mut text = String::new();
            let mut pos = *at;
            let mut resume = None;
            let mut octets = 1;
            let mut hops = 0;
            loop {
                let len = *msg.get(pos).ok_or("name runs off the message")?;
                if len & 0xC0 == 0xC0 {
                    let low = *msg.get(pos + 1).ok_or("pointer runs off the message")?;
                    let target = usize::from(u16::from_be_bytes([len & 0x3F, low]));
                    if target >= pos {
                        return Err(format!("pointer at {pos} does not point backward"));
                    }
                    hops += 1;
                    if hops > 16 {
                        return Err("too many pointers".into());
                    }
                    resume.get_or_insert(pos + 2);
                    pos = target;
                    continue;
                }
                if len > 63 {
                    return Err(format!("label type {len:#x}"));
                }
                pos += 1;
                if len == 0 {
                    break;
                }
                let label = msg
                    .get(pos..pos + usize::from(len))
                    .ok_or("label runs off the message")?;
                octets += 1 + label.len();
                if octets > 255 {
                    return Err("name longer than 255 octets".into());
                }
                text.extend(label.iter().map(|&b| char::from(b)));
                text.push('.');
                pos += label.len();
            }
            *at = resume.unwrap_or(pos);
            if text.is_empty() {
                text.push('.');
            }
            Ok(text)
        }

        fn u16_at(msg: &[u8], at: usize) -> Result<u16, String> {
            be16(msg, at).ok_or_else(|| format!("message ends inside a field at {at}"))
        }

        /// A strict reading of a whole DNS message, written apart from the
        /// responder's own parser: every count is honoured, every name and
        /// length stays inside the message, and nothing follows the last
        /// record.
        fn decode(msg: &[u8]) -> Result<Msg, String> {
            let id = u16_at(msg, 0)?;
            let flags = u16_at(msg, 2)?;
            let mut at = HEADER_LEN;
            let mut questions = Vec::new();
            for _ in 0..u16_at(msg, 4)? {
                let name = read_name(msg, &mut at)?;
                questions.push((name, u16_at(msg, at)?, u16_at(msg, at + 2)?));
                at += 4;
            }
            let mut sections = [Vec::new(), Vec::new(), Vec::new()];
            for (i, section) in sections.iter_mut().enumerate() {
                for _ in 0..u16_at(msg, 6 + 2 * i)? {
                    let name = read_name(msg, &mut at)?;
                    let rtype = u16_at(msg, at)?;
                    let class = u16_at(msg, at + 2)?;
                    let ttl =
                        (u32::from(u16_at(msg, at + 4)?) << 16) | u32::from(u16_at(msg, at + 6)?);
                    let rdlen = usize::from(u16_at(msg, at + 8)?);
                    let rdata = msg
                        .get(at + 10..at + 10 + rdlen)
                        .ok_or("record data runs off the message")?
                        .to_vec();
                    at += 10 + rdlen;
                    section.push(Rec {
                        name,
                        rtype,
                        class,
                        ttl,
                        rdata,
                    });
                }
            }
            if at != msg.len() {
                return Err(format!("{} octets after the last record", msg.len() - at));
            }
            Ok(Msg {
                id,
                flags,
                questions,
                sections,
            })
        }

        /// The uncompressed name at the front of `rdata[skip..]`.
        fn rdata_name(rdata: &[u8], skip: usize) -> String {
            let mut at = skip;
            read_name(rdata, &mut at).unwrap()
        }

        /// The demonstration zone, plus owners only the tests need.
        fn zone() -> Zone {
            let mut text = DEMO_ZONE.to_string();
            text.push_str(
                "dangling    IN CNAME missing\n\
                 loop1       IN CNAME loop2\n\
                 loop2       IN CNAME loop1\n\
                 deleg-alias IN CNAME host.sub\n",
            );
            for c in ["a", "b", "c", "d"] {
                text.push_str(&format!("big IN TXT \"{}\"\n", c.repeat(200)));
            }
            Zone::parse(&text).unwrap()
        }

        /// What every response must satisfy, whatever the query was.
        fn check_response(pkt: &[u8], out: &[u8]) -> Msg {
            let msg =
                decode(out).unwrap_or_else(|e| panic!("response to {pkt:02x?} is malformed: {e}"));
            assert_eq!(Some(msg.id), be16(pkt, 0), "ID is the query's");
            assert_ne!(msg.flags & FLAG_QR, 0, "QR is set");
            assert_eq!(msg.flags & 0x00F0, 0, "RA, Z, AD and CD are clear");
            let has_opt = msg.sections[ADDITIONAL].iter().any(|r| r.rtype == TYPE_OPT);
            let limit = if has_opt { EDNS_UDP_MAX } else { PLAIN_UDP_MAX };
            assert!(out.len() <= limit, "{} octets, limit {limit}", out.len());
            msg
        }

        fn ask(zone: &Zone, pkt: &[u8]) -> Option<Msg> {
            let mut out = Vec::new();
            handle(zone, pkt, &mut out).then(|| check_response(pkt, &out))
        }

        struct Case {
            name: &'static str,
            qtype: u16,
            rcode: u16,
            aa: bool,
            /// Records in the answer, authority and additional sections.
            counts: [usize; 3],
        }

        const fn case(
            name: &'static str,
            qtype: u16,
            rcode: u16,
            aa: bool,
            counts: [usize; 3],
        ) -> Case {
            Case {
                name,
                qtype,
                rcode,
                aa,
                counts,
            }
        }

        #[test]
        fn responses_by_case() {
            const OK: u16 = RCODE_NOERROR;
            const NX: u16 = RCODE_NXDOMAIN;
            let cases = [
                // Exact matches.
                case("www.example.com.", TYPE_A, OK, true, [1, 0, 0]),
                case("www.example.com.", TYPE_AAAA, OK, true, [1, 0, 0]),
                case("www.example.com.", TYPE_ANY, OK, true, [2, 0, 0]),
                case("example.com.", TYPE_SOA, OK, true, [1, 0, 0]),
                case("example.com.", TYPE_NS, OK, true, [2, 0, 0]),
                case("example.com.", TYPE_MX, OK, true, [1, 0, 0]),
                case("example.com.", TYPE_TXT, OK, true, [1, 0, 0]),
                // CNAME at the owner: followed inside the zone, sent alone
                // when its target is outside or delegated, and returned as
                // it is when it is what was asked for.
                case("alias.example.com.", TYPE_A, OK, true, [2, 0, 0]),
                case("alias.example.com.", TYPE_CNAME, OK, true, [1, 0, 0]),
                case("alias.example.com.", TYPE_MX, OK, true, [1, 1, 0]),
                case("ext.example.com.", TYPE_A, OK, true, [1, 0, 0]),
                case("dangling.example.com.", TYPE_A, NX, true, [1, 1, 0]),
                case("deleg-alias.example.com.", TYPE_A, OK, true, [1, 0, 0]),
                // NODATA: the name exists, the type does not.
                case("www.example.com.", TYPE_MX, OK, true, [0, 1, 0]),
                case("www.example.com.", TYPE_CNAME, OK, true, [0, 1, 0]),
                case("www.example.com.", 65_280, OK, true, [0, 1, 0]),
                // Empty non-terminals exist: NODATA, not NXDOMAIN.
                case("ent.example.com.", TYPE_A, OK, true, [0, 1, 0]),
                case("b.ent.example.com.", TYPE_A, OK, true, [0, 1, 0]),
                case("wild.example.com.", TYPE_TXT, OK, true, [0, 1, 0]),
                case("ent.wild.example.com.", TYPE_TXT, OK, true, [0, 1, 0]),
                // NXDOMAIN.
                case("nope.example.com.", TYPE_A, NX, true, [0, 1, 0]),
                case("x.www.example.com.", TYPE_A, NX, true, [0, 1, 0]),
                case("c.b.ent.example.com.", TYPE_A, NX, true, [0, 1, 0]),
                case("x.a.b.ent.example.com.", TYPE_A, NX, true, [0, 1, 0]),
                // Wildcard synthesis: one label or several, never for a name
                // that exists, never across an existing closer ancestor.
                case("x.wild.example.com.", TYPE_TXT, OK, true, [1, 0, 0]),
                case("x.y.wild.example.com.", TYPE_TXT, OK, true, [1, 0, 0]),
                case("x.wild.example.com.", TYPE_A, OK, true, [0, 1, 0]),
                case("*.wild.example.com.", TYPE_TXT, OK, true, [1, 0, 0]),
                case("host.wild.example.com.", TYPE_TXT, OK, true, [0, 1, 0]),
                case("x.host.wild.example.com.", TYPE_TXT, NX, true, [0, 1, 0]),
                case("x.ent.wild.example.com.", TYPE_TXT, NX, true, [0, 1, 0]),
                // A zone cut: a referral, not authoritative, with glue.
                case("sub.example.com.", TYPE_A, OK, false, [0, 2, 1]),
                case("sub.example.com.", TYPE_NS, OK, false, [0, 2, 1]),
                case("x.y.sub.example.com.", TYPE_AAAA, OK, false, [0, 2, 1]),
                case("ns.sub.example.com.", TYPE_A, OK, false, [0, 2, 1]),
                case("sub.example.com.", TYPE_DS, OK, true, [0, 1, 0]),
                // Outside the zone.
                case("www.example.net.", TYPE_A, RCODE_REFUSED, false, [0, 0, 0]),
                case("com.", TYPE_NS, RCODE_REFUSED, false, [0, 0, 0]),
                case(".", TYPE_NS, RCODE_REFUSED, false, [0, 0, 0]),
                case("xexample.com.", TYPE_A, RCODE_REFUSED, false, [0, 0, 0]),
                // Not handled.
                case("example.com.", 252, RCODE_NOTIMP, false, [0, 0, 0]),
                case("example.com.", 251, RCODE_NOTIMP, false, [0, 0, 0]),
                case("example.com.", TYPE_OPT, RCODE_FORMERR, false, [0, 0, 0]),
            ];
            let zone = zone();
            for c in &cases {
                let pkt = query(c.name, c.qtype);
                let msg = ask(&zone, &pkt).unwrap_or_else(|| panic!("{}: no response", c.name));
                let what = format!("{} type {}", c.name, c.qtype);
                assert_eq!(msg.rcode(), c.rcode, "{what}: RCODE");
                assert_eq!(msg.aa(), c.aa, "{what}: AA");
                assert_eq!(msg.counts(), c.counts, "{what}: section counts");
                assert!(!msg.tc(), "{what}: TC");
                assert_eq!(msg.flags & RD, RD, "{what}: RD is echoed");
                assert_eq!(
                    msg.questions,
                    [(c.name.to_string(), c.qtype, CLASS_IN)],
                    "{what}: question is echoed"
                );
                // Every negative answer carries the SOA with the negative TTL.
                if c.aa && c.counts[AUTHORITY] == 1 {
                    let soa = &msg.sections[AUTHORITY][0];
                    assert_eq!(
                        (soa.name.as_str(), soa.rtype, soa.ttl),
                        ("example.com.", TYPE_SOA, 300),
                        "{what}: SOA"
                    );
                }
            }
        }

        #[test]
        fn exact_match_record_data() {
            let zone = zone();
            let msg = ask(&zone, &query("www.example.com.", TYPE_A)).unwrap();
            let a = &msg.sections[ANSWER][0];
            assert_eq!(
                (a.name.as_str(), a.rtype, a.class, a.ttl),
                ("www.example.com.", TYPE_A, CLASS_IN, 3600)
            );
            assert_eq!(a.rdata, [192, 0, 2, 10]);

            let msg = ask(&zone, &query("www.example.com.", TYPE_AAAA)).unwrap();
            let want: Ipv6Addr = "2001:db8::10".parse().unwrap();
            assert_eq!(msg.sections[ANSWER][0].rdata, want.octets());

            let msg = ask(&zone, &query("example.com.", TYPE_MX)).unwrap();
            let mx = &msg.sections[ANSWER][0];
            assert_eq!(mx.rdata[..2], [0, 10]);
            assert_eq!(rdata_name(&mx.rdata, 2), "mail.example.com.");

            let msg = ask(&zone, &query("example.com.", TYPE_SOA)).unwrap();
            let soa = &msg.sections[ANSWER][0];
            assert_eq!(soa.ttl, 3600);
            assert_eq!(rdata_name(&soa.rdata, 0), "ns1.example.com.");
            let numbers = &soa.rdata[soa.rdata.len() - 20..];
            assert_eq!(numbers[..4], 2_026_010_101u32.to_be_bytes());
            assert_eq!(numbers[16..], 300u32.to_be_bytes());

            let msg = ask(&zone, &query("example.com.", TYPE_TXT)).unwrap();
            assert_eq!(msg.sections[ANSWER][0].rdata, b"\x0ev=spf1 mx -all");
        }

        #[test]
        fn cname_is_followed_inside_the_zone() {
            let zone = zone();
            let msg = ask(&zone, &query("alias.example.com.", TYPE_A)).unwrap();
            let [cname, a] = msg.sections[ANSWER].as_slice() else {
                panic!("want a CNAME and its target: {msg:?}");
            };
            assert_eq!(
                (cname.name.as_str(), cname.rtype),
                ("alias.example.com.", TYPE_CNAME)
            );
            assert_eq!(rdata_name(&cname.rdata, 0), "www.example.com.");
            assert_eq!((a.name.as_str(), a.rtype), ("www.example.com.", TYPE_A));
            assert_eq!(a.rdata, [192, 0, 2, 10]);

            // A target outside the zone is the resolver's to follow.
            let msg = ask(&zone, &query("ext.example.com.", TYPE_A)).unwrap();
            assert_eq!(
                rdata_name(&msg.sections[ANSWER][0].rdata, 0),
                "www.example.net."
            );

            // A loop ends at the hop bound with the chain so far.
            let msg = ask(&zone, &query("loop1.example.com.", TYPE_A)).unwrap();
            assert_eq!(msg.rcode(), RCODE_NOERROR);
            assert_eq!(msg.counts(), [CNAME_HOPS + 1, 0, 0]);
        }

        #[test]
        fn wildcard_answers_under_the_query_name() {
            let zone = zone();
            for name in ["x.wild.example.com.", "x.y.wild.example.com."] {
                let msg = ask(&zone, &query(name, TYPE_TXT)).unwrap();
                let txt = &msg.sections[ANSWER][0];
                assert_eq!(
                    (txt.name.as_str(), txt.rtype, txt.ttl),
                    (name, TYPE_TXT, 3600)
                );
                assert_eq!(txt.rdata, b"\x0bsynthesized");
            }
        }

        #[test]
        fn empty_non_terminals_are_found_by_predecessor() {
            let zone = zone();
            for (name, below) in [
                ("example.com.", true),
                ("ent.example.com.", true),
                ("b.ent.example.com.", true),
                ("wild.example.com.", true),
                ("ent.wild.example.com.", true),
                ("sub.example.com.", true),
                ("a.b.ent.example.com.", false),
                ("www.example.com.", false),
                ("en.example.com.", false),
                ("entx.example.com.", false),
                ("nope.example.com.", false),
                ("zzz.example.com.", false),
                // The zone is below `com` and the root, and not below `net`.
                ("com.", true),
                ("net.", false),
                (".", true),
            ] {
                assert_eq!(zone.has_descendants(&wire(name)), below, "{name}");
            }
            // Against a scan of the record table, for every owner, every
            // ancestor of an owner, and a sibling of each.
            let mut probes = Vec::new();
            for node in &zone.nodes {
                let mut starts = [0u8; LABELS_MAX];
                let n = label_starts(&node.name, &mut starts);
                for &s in &starts[..n] {
                    let ancestor = node.name[usize::from(s)..].to_vec();
                    let mut sibling = vec![2, b'z', b'z'];
                    sibling.extend_from_slice(&ancestor);
                    probes.push(sibling);
                    probes.push(ancestor);
                }
            }
            assert!(probes.len() > 100);
            for probe in &probes {
                let scan = zone.nodes.iter().any(|n| is_strictly_below(&n.name, probe));
                assert_eq!(zone.has_descendants(probe), scan, "{probe:02x?}");
            }
        }

        #[test]
        fn greatest_descendant_is_a_full_length_name_below_its_ancestor() {
            let mut index = ExpanseDnsMap::new();
            let mut buf = [0u8; WIRE_NAME_MAX];
            for name in [".", "com.", "example.com.", "a.b.c.d.e.f.example.com."] {
                let name = wire(name);
                let len = max_descendant(&name, &mut buf).unwrap();
                // 255 octets, or 254 when one octet is left that no label fits in.
                assert!(len >= WIRE_NAME_MAX - 1, "{len}");
                assert!(is_strictly_below(&buf[..len], &name));
                // The index accepts it, so it is a wire name.
                index.insert(&buf[..len], 0).unwrap();
            }
            // A name with no room in front of it has nothing below it.
            let long = filled(&[63, 63, 63, 61], b'a', ".");
            assert_eq!(long.len(), WIRE_NAME_MAX);
            assert_eq!(max_descendant(&long, &mut buf), None);
            let nearly = filled(&[63, 63, 63, 60], b'a', ".");
            assert_eq!(max_descendant(&nearly, &mut buf), None);
            let room_for_one = filled(&[63, 63, 63, 59], b'a', ".");
            assert_eq!(max_descendant(&room_for_one, &mut buf), Some(WIRE_NAME_MAX));
            assert_eq!(buf[..2], [1, 0xFF]);
        }

        #[test]
        fn referral_carries_the_cut_and_its_glue() {
            let zone = zone();
            let msg = ask(&zone, &query("deep.sub.example.com.", TYPE_A)).unwrap();
            assert!(!msg.aa());
            assert_eq!(msg.counts(), [0, 2, 1]);
            let mut servers = Vec::new();
            for ns in &msg.sections[AUTHORITY] {
                assert_eq!((ns.name.as_str(), ns.rtype), ("sub.example.com.", TYPE_NS));
                servers.push(rdata_name(&ns.rdata, 0));
            }
            servers.sort();
            assert_eq!(
                servers,
                ["ns.elsewhere.example.net.", "ns.sub.example.com."]
            );
            let glue = &msg.sections[ADDITIONAL][0];
            assert_eq!(
                (glue.name.as_str(), glue.rtype),
                ("ns.sub.example.com.", TYPE_A)
            );
            assert_eq!(glue.rdata, [192, 0, 2, 53]);
        }

        #[test]
        fn question_case_is_preserved() {
            let zone = zone();
            let pkt = query("wWw.ExAmPlE.cOm.", TYPE_A);
            let mut out = Vec::new();
            assert!(handle(&zone, &pkt, &mut out));
            // The question comes back octet for octet.
            assert_eq!(out[HEADER_LEN..pkt.len()], pkt[HEADER_LEN..]);
            // The answer's owner is a pointer to it.
            assert_eq!(out[pkt.len()..pkt.len() + 2], [0xC0, 0x0C]);
            let msg = check_response(&pkt, &out);
            let a = &msg.sections[ANSWER][0];
            assert_eq!(a.name, "wWw.ExAmPlE.cOm.");
            assert_eq!(a.rdata, [192, 0, 2, 10]);

            // A name that only shares a suffix with the question points at
            // that suffix: the SOA's owner in a negative answer.
            let pkt = query("NoPe.Example.COM.", TYPE_A);
            let msg = ask(&zone, &pkt).unwrap();
            assert_eq!(msg.rcode(), RCODE_NXDOMAIN);
            assert_eq!(msg.sections[AUTHORITY][0].name, "Example.COM.");
        }

        #[test]
        fn answer_that_does_not_fit_is_truncated() {
            let zone = zone();
            let plain = query("big.example.com.", TYPE_TXT);

            // Four records of 213 octets do not fit in 512.
            let mut out = Vec::new();
            assert!(handle(&zone, &plain, &mut out));
            let msg = check_response(&plain, &out);
            assert!(msg.tc());
            assert!(msg.aa());
            assert_eq!(msg.rcode(), RCODE_NOERROR);
            assert_eq!(msg.counts(), [0, 0, 0]);
            assert_eq!(out.len(), plain.len(), "header and question only");

            // They fit in the EDNS size the responder honours.
            let big = with_additional(plain.clone(), &opt(4096, 0, 0));
            let msg = ask(&zone, &big).unwrap();
            assert!(!msg.tc());
            assert_eq!(msg.counts(), [4, 0, 1]);
            let mut texts: Vec<u8> = msg.sections[ANSWER].iter().map(|r| r.rdata[1]).collect();
            texts.sort_unstable();
            assert_eq!(texts, b"abcd");
            assert!(
                msg.sections[ANSWER]
                    .iter()
                    .all(|r| r.rdata.len() == 201 && r.rdata[0] == 200)
            );

            // A smaller EDNS size truncates again, and the OPT record stays.
            let small = with_additional(plain, &opt(600, 0, 0));
            let msg = ask(&zone, &small).unwrap();
            assert!(msg.tc());
            assert_eq!(msg.counts(), [0, 0, 1]);
        }

        #[test]
        fn opt_record_is_answered() {
            let zone = zone();
            let plain = query("www.example.com.", TYPE_A);

            // No OPT in, no OPT out.
            let msg = ask(&zone, &plain).unwrap();
            assert_eq!(msg.counts(), [1, 0, 0]);

            let msg = ask(
                &zone,
                &with_additional(plain.clone(), &opt(1232, 0, 0x8000)),
            )
            .unwrap();
            assert_eq!(msg.counts(), [1, 0, 1]);
            let o = &msg.sections[ADDITIONAL][0];
            assert_eq!((o.name.as_str(), o.rtype), (".", TYPE_OPT));
            assert_eq!(usize::from(o.class), EDNS_UDP_MAX);
            assert_eq!(o.ttl, 0x8000, "version 0, DO echoed");
            assert!(o.rdata.is_empty());

            // An option is skipped, not answered.
            let cookie = with_additional(plain.clone(), &opt_with_option(1232, 0));
            let msg = ask(&zone, &cookie).unwrap();
            assert_eq!(msg.rcode(), RCODE_NOERROR);
            assert_eq!(msg.counts(), [1, 0, 1]);
            assert_eq!(msg.sections[ADDITIONAL][0].ttl, 0);
            assert!(msg.sections[ADDITIONAL][0].rdata.is_empty());

            // A version this responder does not speak: BADVERS, split
            // between the header and the OPT record.
            let msg = ask(&zone, &with_additional(plain, &opt(1232, 1, 0))).unwrap();
            assert_eq!(msg.rcode(), 0);
            assert_eq!(msg.counts(), [0, 0, 1]);
            assert_eq!(
                msg.sections[ADDITIONAL][0].ttl >> 24,
                u32::from(RCODE_BADVERS >> 4)
            );
        }

        #[test]
        fn packets_it_does_not_handle() {
            let zone = zone();
            let good = query("www.example.com.", TYPE_A);
            let rcode_of =
                |pkt: &[u8]| ask(&zone, pkt).map(|m| (m.rcode(), m.questions.len(), m.counts()));
            let none = [0, 0, 0];

            // Too short for a header, or a response: nothing is sent.
            assert_eq!(rcode_of(&good[..11]), None);
            assert_eq!(rcode_of(&[]), None);
            let mut response = good.clone();
            response[2] |= 0x80;
            assert_eq!(rcode_of(&response), None);

            // Another opcode (NOTIFY): NOTIMP, opcode echoed, header only.
            let mut notify = good.clone();
            notify[2] |= 4 << 3;
            let msg = ask(&zone, &notify).unwrap();
            assert_eq!(
                (msg.rcode(), msg.flags & FLAG_OPCODE),
                (RCODE_NOTIMP, 4 << 11)
            );
            assert_eq!(msg.questions.len(), 0);

            // Counts a query cannot have.
            for (at, value) in [(5, 0), (5, 2), (7, 1), (9, 1)] {
                let mut pkt = good.clone();
                pkt[at] = value;
                assert_eq!(
                    rcode_of(&pkt),
                    Some((RCODE_FORMERR, 0, none)),
                    "count at {at}"
                );
            }

            // A compression pointer, a reserved label type and an
            // over-long label where the question's name starts, and a
            // pointer where it ends.
            for lead in [0xC0, 0x80, 0x40] {
                let pkt = query_raw(&[lead, 0x0C, 0], TYPE_A, CLASS_IN);
                assert_eq!(rcode_of(&pkt), Some((RCODE_FORMERR, 0, none)), "{lead:#x}");
            }
            let pkt = query_raw(b"\x03www\xC0\x0C", TYPE_A, CLASS_IN);
            assert_eq!(rcode_of(&pkt), Some((RCODE_FORMERR, 0, none)));

            // 255 octets is a name; 256 is not.
            let name = filled(&[63, 63, 63, 49], b'a', "example.com.");
            assert_eq!(name.len(), WIRE_NAME_MAX);
            let pkt = query_raw(&name, TYPE_A, CLASS_IN);
            assert_eq!(rcode_of(&pkt), Some((RCODE_NXDOMAIN, 1, [0, 1, 0])));
            let name = filled(&[63, 63, 63, 50], b'a', "example.com.");
            let pkt = query_raw(&name, TYPE_A, CLASS_IN);
            assert_eq!(rcode_of(&pkt), Some((RCODE_FORMERR, 0, none)));

            // The question cut short.
            assert_eq!(
                rcode_of(&good[..good.len() - 1]),
                Some((RCODE_FORMERR, 0, none))
            );

            // Classes other than IN.
            for class in [3, 4, 254, 255] {
                let pkt = query_raw(&wire("www.example.com."), TYPE_A, class);
                assert_eq!(
                    rcode_of(&pkt),
                    Some((RCODE_REFUSED, 1, none)),
                    "class {class}"
                );
            }

            // Octets after the last record.
            let mut trailing = good.clone();
            trailing.push(0);
            assert_eq!(rcode_of(&trailing), Some((RCODE_FORMERR, 1, none)));

            // An additional record that is not OPT.
            let mut a = wire("www.example.com.");
            a.extend_from_slice(&[0, 1, 0, 1, 0, 0, 0, 0, 0, 4, 1, 2, 3, 4]);
            assert_eq!(
                rcode_of(&with_additional(good.clone(), &a)),
                Some((RCODE_FORMERR, 1, none))
            );

            // An OPT record not owned by the root, two OPT records, and an
            // option that overruns the record. An OPT record read before
            // the error is still answered.
            let mut owned = wire("x.");
            owned.extend_from_slice(&opt(1232, 0, 0)[1..]);
            assert_eq!(
                rcode_of(&with_additional(good.clone(), &owned)),
                Some((RCODE_FORMERR, 1, none))
            );
            let once = with_additional(good.clone(), &opt(1232, 0, 0));
            assert_eq!(
                rcode_of(&with_additional(once, &opt(1232, 0, 0))),
                Some((RCODE_FORMERR, 1, [0, 0, 1]))
            );
            let mut overrun = opt(1232, 0, 0);
            overrun.truncate(overrun.len() - 2);
            overrun.extend_from_slice(&[0, 6, 0, 10, 0, 9, 1, 2]);
            assert_eq!(
                rcode_of(&with_additional(good.clone(), &overrun)),
                Some((RCODE_FORMERR, 1, none))
            );
            // ARCOUNT says one record and none follows.
            let mut missing = good.clone();
            missing[11] = 1;
            assert_eq!(rcode_of(&missing), Some((RCODE_FORMERR, 1, none)));
        }

        #[test]
        fn zone_file_errors_name_their_line() {
            const HEAD: &str = "$ORIGIN example.com.\n$TTL 60\n@ IN SOA ns hostmaster 1 2 3 4 5\n";
            let cases = [
                ("www IN SRV 0 0 80 www\n", 4, "unsupported"),
                ("www CH A 192.0.2.1\n", 4, "unsupported"),
                ("www IN A 192.0.2.1\n  IN A 192.0.2.2\n", 5, "owner"),
                ("www IN TXT ( \"a\"\n", 4, "( )"),
                ("www IN A 192.0.2.256\n", 4, "IPv4"),
                ("www IN AAAA 192.0.2.1\n", 4, "IPv6"),
                ("www IN A\n", 4, "number of fields"),
                ("www IN MX mail\n", 4, "number of fields"),
                ("www IN MX 65536 mail\n", 4, "preference"),
                ("www IN A 192.0.2.1\nwww IN CNAME mail\n", 5, "CNAME"),
                ("www IN CNAME mail\nwww IN A 192.0.2.1\n", 5, "CNAME"),
                ("www IN CNAME a\nwww IN CNAME b\n", 5, "at most one"),
                ("www 60 IN A 192.0.2.1\nwww 61 IN A 192.0.2.2\n", 5, "TTL"),
                ("www 1h IN A 192.0.2.1\n", 4, "TTL"),
                ("www 2147483648 IN A 192.0.2.1\n", 4, "TTL"),
                ("www.example.net. IN A 192.0.2.1\n", 4, "outside the zone"),
                ("other IN SOA ns hostmaster 1 2 3 4 5\n", 4, "second SOA"),
                ("$INCLUDE other.zone\n", 4, "directive"),
                ("$ORIGIN example.net\n", 4, "absolute"),
                ("a..b IN A 192.0.2.1\n", 4, "empty label"),
                ("www IN TXT \"open\n", 4, "unterminated"),
                ("a\\.b IN A 192.0.2.1\n", 4, "escapes"),
            ];
            for (tail, line, word) in cases {
                let err = Zone::parse(&format!("{HEAD}{tail}"))
                    .err()
                    .unwrap_or_else(|| panic!("{tail:?} loaded"));
                assert_eq!(err.line, line, "{tail:?}: {err}");
                assert!(err.msg.contains(word), "{tail:?}: {err}");
            }
            let long = format!("{}.example.com. IN A 192.0.2.1\n", "a".repeat(64));
            assert_eq!(Zone::parse(&format!("{HEAD}{long}")).err().unwrap().line, 4);

            // Errors that are not HEAD's.
            let err = Zone::parse("www IN A 192.0.2.1\n").err().unwrap();
            assert_eq!((err.line, err.msg.contains("$ORIGIN")), (1, true));
            let err = Zone::parse("www.example.com. IN A 192.0.2.1\n")
                .err()
                .unwrap();
            assert_eq!((err.line, err.msg.contains("TTL")), (1, true));
            let err = Zone::parse("$TTL 60\nwww.example.com. IN A 192.0.2.1\n")
                .err()
                .unwrap();
            assert_eq!((err.line, err.msg.contains("SOA")), (0, true));

            // What the subset does accept: TTL and class in either order or
            // absent, mixed-case mnemonics, comments, quoted escapes.
            let zone = Zone::parse(
                "$TTL 60 ; default\n\
                 example.com. in soa ns.example.com. h.example.com. 1 2 3 4 5\n\
                 a.example.com. 30 IN A 192.0.2.1 ; trailing\n\
                 b.example.com. IN 30 a 192.0.2.2\n\
                 c.example.com. A 192.0.2.3\n\
                 c.example.com. A 192.0.2.3\n\
                 t.example.com. TXT \"semi;colon\" \"q\\\"\\065\" bare\n",
            )
            .unwrap();
            assert_eq!(zone.counts(), (5, 5), "the duplicate record is dropped");
            let msg = ask(&zone, &query("t.example.com.", TYPE_TXT)).unwrap();
            assert_eq!(
                msg.sections[ANSWER][0].rdata,
                b"\x0asemi;colon\x03q\"A\x04bare"
            );
            let msg = ask(&zone, &query("b.example.com.", TYPE_A)).unwrap();
            assert_eq!(msg.sections[ANSWER][0].ttl, 30);
        }

        #[test]
        fn demo_zone_loads() {
            let zone = Zone::parse(DEMO_ZONE).unwrap();
            assert_eq!(zone.counts(), (13, 19));
        }

        /// xorshift64, fixed seed: the sweep is the same on every run.
        struct Rng(u64);

        impl Rng {
            fn next_u64(&mut self) -> u64 {
                self.0 ^= self.0 << 13;
                self.0 ^= self.0 >> 7;
                self.0 ^= self.0 << 17;
                self.0
            }
            fn below(&mut self, n: usize) -> usize {
                usize::try_from(self.next_u64() % (n as u64)).unwrap()
            }
            fn byte(&mut self) -> u8 {
                self.next_u64().to_le_bytes()[3]
            }
            fn fill(&mut self, buf: &mut [u8]) {
                for b in buf {
                    *b = self.byte();
                }
            }
        }

        /// Valid queries that between them reach every kind of answer.
        fn seeds() -> Vec<Vec<u8>> {
            vec![
                query("www.example.com.", TYPE_A),
                query("x.Y.wild.example.com.", TYPE_TXT),
                query("deep.sub.example.com.", TYPE_AAAA),
                query("b.ent.example.com.", TYPE_ANY),
                query("loop1.example.com.", TYPE_A),
                with_additional(
                    query("big.example.com.", TYPE_TXT),
                    &opt_with_option(4096, 0x8000),
                ),
                with_additional(query("nope.example.com.", TYPE_MX), &opt(512, 0, 0)),
                query_raw(
                    &filled(&[63, 63, 63, 49], 0xFF, "example.com."),
                    TYPE_A,
                    CLASS_IN,
                ),
            ]
        }

        /// Runs one packet; a response, if any, must be a well-formed
        /// message. Returns whether one was sent.
        fn survives(zone: &Zone, pkt: &[u8], out: &mut Vec<u8>) -> bool {
            let sent = handle(zone, pkt, out);
            if sent {
                check_response(pkt, out);
            } else {
                assert!(
                    pkt.len() < HEADER_LEN || pkt[2] & 0x80 != 0,
                    "a query with a whole header is always answered: {pkt:02x?}"
                );
            }
            sent
        }

        #[test]
        fn every_prefix_of_a_query_is_survived() {
            let zone = zone();
            let mut out = Vec::new();
            for seed in seeds() {
                assert!(survives(&zone, &seed, &mut out));
                assert_ne!(be16(&out, 2).unwrap() & 0xF, RCODE_FORMERR);
                for len in 0..seed.len() {
                    let sent = survives(&zone, &seed[..len], &mut out);
                    assert_eq!(sent, len >= HEADER_LEN, "prefix of {len} octets");
                    if sent {
                        // No prefix is the query it was cut from.
                        let rcode = be16(&out, 2).unwrap() & 0xF;
                        assert_eq!(rcode, RCODE_FORMERR, "prefix of {len} octets");
                    }
                }
            }
        }

        #[test]
        fn pseudo_random_packets_are_survived() {
            const PACKETS: usize = 100_000;
            let zone = zone();
            let seeds = seeds();
            let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
            let mut out = Vec::new();
            let mut buf = [0u8; 600];

            // Octets with no structure at all.
            let mut answered = 0;
            for _ in 0..PACKETS {
                let len = rng.below(buf.len());
                rng.fill(&mut buf[..len]);
                answered += usize::from(survives(&zone, &buf[..len], &mut out));
            }
            assert!(answered > PACKETS / 4, "{answered}");

            // A header that passes the first checks, in front of random octets.
            let mut answered = 0;
            for _ in 0..PACKETS {
                let len = HEADER_LEN + rng.below(buf.len() - HEADER_LEN);
                rng.fill(&mut buf[..len]);
                buf[2] &= 0x07;
                buf[4..11].copy_from_slice(&[0, 1, 0, 0, 0, 0, 0]);
                buf[11] = rng.byte() % 3;
                answered += usize::from(survives(&zone, &buf[..len], &mut out));
            }
            assert_eq!(answered, PACKETS);

            // Valid queries with a few octets changed, some cut short, some
            // with octets appended.
            let mut answered = 0;
            let mut not_formerr = 0;
            for _ in 0..PACKETS {
                let mut pkt = seeds[rng.below(seeds.len())].clone();
                for _ in 0..1 + rng.below(3) {
                    let at = rng.below(pkt.len());
                    pkt[at] = rng.byte();
                }
                match rng.below(8) {
                    0 => pkt.truncate(rng.below(pkt.len() + 1)),
                    1 => {
                        let extra = rng.below(40);
                        rng.fill(&mut buf[..extra]);
                        pkt.extend_from_slice(&buf[..extra]);
                    }
                    _ => {}
                }
                if survives(&zone, &pkt, &mut out) {
                    answered += 1;
                    not_formerr += usize::from(out[3] & 0xF != 1);
                }
            }
            // The sweep reaches past the parser: most mutants are answered,
            // and many of them from the zone.
            assert!(answered > PACKETS / 2, "{answered}");
            assert!(not_formerr > PACKETS / 10, "{not_formerr}");
        }
    }
}
