use cranelift_codegen::ir::Type;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Iv {
    pub lo: Option<i128>,
    pub hi: Option<i128>,
}

fn both(a: Option<i128>, b: Option<i128>, f: impl Fn(i128, i128) -> Option<i128>) -> Option<i128> {
    a.zip(b).and_then(|(a, b)| f(a, b))
}

impl Iv {
    pub const ANY: Iv = Iv { lo: None, hi: None };

    pub fn exact(k: i128) -> Iv {
        Iv { lo: Some(k), hi: Some(k) }
    }

    pub fn new(lo: i128, hi: i128) -> Iv {
        Iv { lo: Some(lo), hi: Some(hi) }
    }

    pub fn of_type(ty: Type) -> Iv {
        match ty.bits() {
            bits @ 1..=64 if ty.is_int() => Iv::new(-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1),
            _ => Iv::ANY,
        }
    }

    pub fn unsigned(bits: u32) -> Iv {
        Iv::new(0, (1i128 << bits) - 1)
    }

    pub fn single(self) -> Option<i128> {
        self.lo.filter(|&lo| self.hi == Some(lo))
    }

    pub fn within(self, outer: Iv) -> bool {
        let below = match (outer.lo, self.lo) {
            (None, _) => true,
            (Some(o), Some(s)) => s >= o,
            (Some(_), None) => false,
        };
        let above = match (outer.hi, self.hi) {
            (None, _) => true,
            (Some(o), Some(s)) => s <= o,
            (Some(_), None) => false,
        };
        below && above
    }

    pub fn nonnegative(self) -> bool {
        self.lo.is_some_and(|lo| lo >= 0)
    }

    pub fn join(self, other: Iv) -> Iv {
        Iv { lo: both(self.lo, other.lo, |a, b| Some(a.min(b))), hi: both(self.hi, other.hi, |a, b| Some(a.max(b))) }
    }

    pub fn meet(self, other: Iv) -> Iv {
        let lo = match (self.lo, other.lo) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        let hi = match (self.hi, other.hi) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Iv { lo, hi }
    }

    pub fn widen(self, newer: Iv) -> Iv {
        Iv {
            lo: self.lo.zip(newer.lo).and_then(|(a, b)| (b >= a).then_some(a)),
            hi: self.hi.zip(newer.hi).and_then(|(a, b)| (b <= a).then_some(a)),
        }
    }

    pub fn plus(self, other: Iv) -> Iv {
        Iv { lo: both(self.lo, other.lo, i128::checked_add), hi: both(self.hi, other.hi, i128::checked_add) }
    }

    pub fn minus(self, other: Iv) -> Iv {
        Iv { lo: both(self.lo, other.hi, i128::checked_sub), hi: both(self.hi, other.lo, i128::checked_sub) }
    }

    pub fn scale(self, k: i128) -> Iv {
        let (a, b) = (self.lo.and_then(|x| x.checked_mul(k)), self.hi.and_then(|x| x.checked_mul(k)));
        match k >= 0 {
            true => Iv { lo: a, hi: b },
            false => Iv { lo: b, hi: a },
        }
    }

    pub fn times(self, other: Iv) -> Iv {
        let corners: Option<Vec<i128>> = [(self.lo, other.lo), (self.lo, other.hi), (self.hi, other.lo), (self.hi, other.hi)]
            .into_iter()
            .map(|(a, b)| both(a, b, i128::checked_mul))
            .collect();
        match corners {
            Some(c) => Iv { lo: c.iter().min().copied(), hi: c.iter().max().copied() },
            None => Iv::ANY,
        }
    }

    pub fn fitted(self, ty: Type) -> Iv {
        match self.within(Iv::of_type(ty)) {
            true => self,
            false => Iv::of_type(ty),
        }
    }
}
