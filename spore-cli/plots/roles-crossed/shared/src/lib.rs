pub struct Thing {
    pub n: i64,
    #[cfg(feature = "wide")]
    pub wide: i64,
}

pub fn thing() -> Thing {
    Thing {
        n: 1,
        #[cfg(feature = "wide")]
        wide: 2,
    }
}

pub fn takes(t: Thing) -> i64 {
    t.n
}
