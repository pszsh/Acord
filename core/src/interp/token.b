```rust
fn shown_after(program: &str, expr: &str) -> Result<String, String> {
    crate::interp::__sapling::shown_after(program, expr)
}
```

seed compound_assignment {
    make shown_after("let x = 7\nx += 1", "x") when "8"
    break shown_after("let x = 7\nx + = 1", "x") when "8"

    seed compound_assignment {
        make shown_after("let a = -7;\na /= 2;", "a") when "-3"
        break shown_after("let a = -7\na /= 2", "a") when "-3"
    }

    seed compound_assignment {
        make shown_after("let p = {n: 1}\np.n <<= 3", "p.n") when "8"
        break shown_after("let p = {n: 1}\np.n << 3 <= 8", "p.n") when "8"
    }
}
