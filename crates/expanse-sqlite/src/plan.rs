//! xBestIndex planning, as a pure function of the constraints SQLite offers.
//!
//! Kept apart from the FFI so the decision can be unit-tested without a
//! connection, and replaced as one unit. The plan is encoded in `idxNum`;
//! xFilter decodes it with [`Plan::from_idx_num`].
//!
//! Every constraint the plan uses is passed with `omit = false`: SQLite
//! re-evaluates it on every row returned. The scan only has to return a
//! *superset* of the matching rows, which is what lets xFilter treat a
//! right-hand side the key type cannot represent (a REAL bound on the integer
//! key, an INTEGER bound on the text key) as no bound at all.

/// The key column's index in both tables' declared schema.
pub const KEY_COLUMN: i32 = 0;

/// A constraint operator, reduced to the ones the planner uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// `=`
    Eq,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// Anything else (`!=`, `LIKE`, `IS`, …): never used for the scan.
    Other,
}

/// One entry of `aConstraint`, as the planner needs it.
#[derive(Clone, Copy, Debug)]
pub struct Constraint {
    /// The constrained column (`-1` is the rowid).
    pub column: i32,
    /// The operator.
    pub op: Op,
    /// Whether SQLite allows the constraint in this plan.
    pub usable: bool,
    /// Whether the comparison's collation is `BINARY`. A range under any other
    /// collation (`NOCASE`, `RTRIM`) does not follow the backend's byte order,
    /// so it cannot bound the scan.
    pub binary: bool,
}

/// `idxNum` bits.
const EQ: i32 = 1;
const LO: i32 = 2;
const LO_INCL: i32 = 4;
const HI: i32 = 8;
const HI_INCL: i32 = 16;
const DESC: i32 = 32;

/// The chosen access path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// A point lookup: argv\[0\] is the key.
    pub eq: bool,
    /// A lower bound is in argv, inclusive or not.
    pub lo: Option<bool>,
    /// An upper bound is in argv (after the lower one), inclusive or not.
    pub hi: Option<bool>,
    /// Scan in descending key order.
    pub desc: bool,
}

/// The planner's answer: the plan, which constraint feeds which argv slot,
/// and the hints SQLite's cost model reads.
#[derive(Debug, PartialEq)]
pub struct Choice {
    /// The plan, also encoded as [`Plan::idx_num`].
    pub plan: Plan,
    /// `(constraint index, argvIndex)` pairs, argvIndex 1-based.
    pub argv: Vec<(usize, i32)>,
    /// Whether the output order satisfies the ORDER BY.
    pub order_consumed: bool,
    /// Estimated rows returned.
    pub rows: i64,
    /// Estimated cost.
    pub cost: f64,
}

impl Plan {
    /// `idxNum` for this plan.
    #[must_use]
    pub fn idx_num(self) -> i32 {
        let mut n = 0;
        if self.eq {
            n |= EQ;
        }
        if let Some(incl) = self.lo {
            n |= LO | if incl { LO_INCL } else { 0 };
        }
        if let Some(incl) = self.hi {
            n |= HI | if incl { HI_INCL } else { 0 };
        }
        if self.desc {
            n |= DESC;
        }
        n
    }

    /// The plan `idx_num` encodes.
    #[must_use]
    pub fn from_idx_num(n: i32) -> Self {
        Plan {
            eq: n & EQ != 0,
            lo: (n & LO != 0).then_some(n & LO_INCL != 0),
            hi: (n & HI != 0).then_some(n & HI_INCL != 0),
            desc: n & DESC != 0,
        }
    }
}

/// Plans a scan for `constraints` and `order_by` (`(column, desc)` terms)
/// over a table of `n` rows.
#[must_use]
pub fn choose(constraints: &[Constraint], order_by: &[(i32, bool)], n: u64) -> Choice {
    let on_key = |c: &&(usize, &Constraint)| c.1.column == KEY_COLUMN && c.1.usable;
    let indexed: Vec<(usize, &Constraint)> = constraints.iter().enumerate().collect();

    // ORDER BY key [ASC|DESC] is satisfied by a scan in that direction; no
    // ORDER BY at all is satisfied by any order.
    let (order_consumed, desc) = match order_by {
        [] => (true, false),
        [(col, desc)] if *col == KEY_COLUMN => (true, *desc),
        _ => (false, false),
    };

    // A point lookup, under BINARY only: `key = 'a' COLLATE NOCASE` also
    // matches the stored key `A`, which a byte lookup of `a` would miss.
    if let Some(&(i, _)) = indexed
        .iter()
        .filter(on_key)
        .find(|c| c.1.op == Op::Eq && c.1.binary)
    {
        return Choice {
            plan: Plan {
                eq: true,
                desc,
                ..Plan::default()
            },
            argv: vec![(i, 1)],
            order_consumed,
            rows: 1,
            cost: 1.0,
        };
    }

    let lo = indexed
        .iter()
        .filter(on_key)
        .find(|c| c.1.binary && matches!(c.1.op, Op::Gt | Op::Ge));
    let hi = indexed
        .iter()
        .filter(on_key)
        .find(|c| c.1.binary && matches!(c.1.op, Op::Lt | Op::Le));

    let mut argv = Vec::new();
    let mut plan = Plan {
        desc,
        ..Plan::default()
    };
    if let Some(&(i, c)) = lo {
        argv.push((i, argv.len() as i32 + 1));
        plan.lo = Some(c.op == Op::Ge);
    }
    if let Some(&(i, c)) = hi {
        argv.push((i, argv.len() as i32 + 1));
        plan.hi = Some(c.op == Op::Le);
    }

    // A seek costs about one descent; the scan, the rows it returns. The
    // fractions are SQLite's own defaults for one and two range bounds.
    let full = n.max(1) as f64;
    let rows = match (plan.lo.is_some(), plan.hi.is_some()) {
        (true, true) => full / 64.0,
        (true, false) | (false, true) => full / 4.0,
        (false, false) => full,
    };
    let seek = if argv.is_empty() {
        0.0
    } else {
        1.0 + full.log2()
    };
    Choice {
        plan,
        argv,
        order_consumed,
        rows: rows.ceil() as i64,
        cost: seek + rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(column: i32, op: Op) -> Constraint {
        Constraint {
            column,
            op,
            usable: true,
            binary: true,
        }
    }

    #[test]
    fn idx_num_round_trips_every_plan() {
        for n in 0..64 {
            // LO_INCL without LO and HI_INCL without HI are not plans.
            if (n & LO_INCL != 0 && n & LO == 0) || (n & HI_INCL != 0 && n & HI == 0) {
                continue;
            }
            assert_eq!(Plan::from_idx_num(n).idx_num(), n, "idx_num {n}");
        }
    }

    #[test]
    fn equality_on_the_key_is_a_point_lookup() {
        let ch = choose(&[c(1, Op::Eq), c(0, Op::Gt), c(0, Op::Eq)], &[], 1000);
        assert!(ch.plan.eq);
        assert_eq!(ch.argv, vec![(2, 1)]);
        assert_eq!(ch.rows, 1);
    }

    #[test]
    fn range_bounds_take_argv_lower_first() {
        let ch = choose(&[c(0, Op::Le), c(0, Op::Gt)], &[], 1000);
        assert_eq!(ch.plan.lo, Some(false));
        assert_eq!(ch.plan.hi, Some(true));
        assert_eq!(ch.argv, vec![(1, 1), (0, 2)]);
        assert!(!ch.plan.eq);
    }

    #[test]
    fn unusable_non_key_and_non_binary_constraints_are_ignored() {
        let mut unusable = c(0, Op::Eq);
        unusable.usable = false;
        let mut nocase = c(0, Op::Ge);
        nocase.binary = false;
        let ch = choose(&[unusable, c(1, Op::Lt), nocase, c(0, Op::Other)], &[], 10);
        assert_eq!(ch.plan, Plan::default());
        assert!(ch.argv.is_empty());
        assert_eq!(ch.rows, 10);
    }

    #[test]
    fn order_by_key_is_consumed_in_either_direction() {
        let asc = choose(&[], &[(0, false)], 10);
        assert!(asc.order_consumed && !asc.plan.desc);
        let desc = choose(&[], &[(0, true)], 10);
        assert!(desc.order_consumed && desc.plan.desc);
        let other = choose(&[], &[(1, false)], 10);
        assert!(!other.order_consumed && !other.plan.desc);
        let two = choose(&[], &[(0, false), (1, false)], 10);
        assert!(!two.order_consumed);
    }

    #[test]
    fn a_bounded_scan_is_estimated_cheaper_than_a_full_one() {
        let full = choose(&[], &[], 1 << 20);
        let one = choose(&[c(0, Op::Gt)], &[], 1 << 20);
        let two = choose(&[c(0, Op::Gt), c(0, Op::Lt)], &[], 1 << 20);
        let point = choose(&[c(0, Op::Eq)], &[], 1 << 20);
        assert!(point.cost < two.cost && two.cost < one.cost && one.cost < full.cost);
    }
}
