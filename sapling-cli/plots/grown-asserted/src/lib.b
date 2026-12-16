seed guarded {
    make guarded(-1) when Err("a guarded value is never negative")
    break guarded(1) when Err("a guarded value is never negative")
}

seed summed {
    make summed(200, 100) when Err("attempt to add with overflow")
    break summed(100, 100) when Err("attempt to add with overflow")
}
