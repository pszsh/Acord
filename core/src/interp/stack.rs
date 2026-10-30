pub fn grown<R>(walk: impl FnOnce() -> R) -> R {
    stacker::maybe_grow(64 * 1024, 2 * 1024 * 1024, walk)
}

pub fn deep<R>(walk: impl FnOnce() -> R) -> R {
    stacker::grow(512 * 1024 * 1024, walk)
}
