seed reach {
    make reach("fn a() {\n    1\n}\n", "fn a() {\n    2\n}\n") when ["0..16"]
    break reach("fn a() -> u8 {\n    1\n}\n", "fn a() -> u16 {\n    1\n}\n") when ["0..16"]
}

seed reach {
    make reach("fn a() -> u8 {\n    1\n}\n", "fn a() -> u16 {\n    1\n}\n") when Err("the edit is outside every function's body")
    break reach("fn a() -> u8 {\n    1\n}\n", "fn a() -> u8 {\n    2\n}\n") when Err("the edit is outside every function's body")
}

seed reach {
    make reach("#[inline]\nfn a() {\n    1\n}\n", "#[inline]\nfn a() {\n    2\n}\n") when Err("`a` is #[inline]")
    break reach("#[inline(never)]\nfn a() {\n    1\n}\n", "#[inline(never)]\nfn a() {\n    2\n}\n") when Err("`a` is #[inline]")
}

seed reach {
    make reach("#[inline(never)]\nfn a() {\n    1\n}\n", "#[inline(never)]\nfn a() {\n    2\n}\n") when ["17..33"]
    break reach("#[inline]\nfn a() {\n    1\n}\n", "#[inline]\nfn a() {\n    2\n}\n") when ["17..33"]
}

seed reach {
    make reach("fn a<T>(x: T) -> T {\n    let _ = 1;\n    x\n}\n", "fn a<T>(x: T) -> T {\n    let _ = 2;\n    x\n}\n") when Err("`a` is generic")
    break reach("fn a<'x>(x: &'x u8) -> u8 {\n    *x + 1\n}\n", "fn a<'x>(x: &'x u8) -> u8 {\n    *x + 2\n}\n") when Err("`a` is generic")
}

seed reach {
    make reach("fn a(x: impl Copy) -> u8 {\n    1\n}\n", "fn a(x: impl Copy) -> u8 {\n    2\n}\n") when Err("`a` is generic")
    break reach("fn a(x: u8) -> u8 {\n    1\n}\n", "fn a(x: u8) -> u8 {\n    2\n}\n") when Err("`a` is generic")
}

seed reach {
    make reach("struct S<T>(T);\nimpl<T> S<T> {\n    fn a(&self) -> u8 {\n        1\n    }\n}\n", "struct S<T>(T);\nimpl<T> S<T> {\n    fn a(&self) -> u8 {\n        2\n    }\n}\n") when Err("`a` is a method of a generic impl")
    break reach("struct S;\nimpl S {\n    fn a(&self) -> u8 {\n        1\n    }\n}\n", "struct S;\nimpl S {\n    fn a(&self) -> u8 {\n        2\n    }\n}\n") when Err("`a` is a method of a generic impl")
}

seed reach {
    make reach("struct S;\nimpl S {\n    fn a(&self) -> u8 {\n        1\n    }\n}\n", "struct S;\nimpl S {\n    fn a(&self) -> u8 {\n        2\n    }\n}\n") when ["23..58"]
    break reach("struct S<T>(T);\nimpl<T> S<T> {\n    fn a(&self) -> u8 {\n        1\n    }\n}\n", "struct S<T>(T);\nimpl<T> S<T> {\n    fn a(&self) -> u8 {\n        2\n    }\n}\n") when ["23..58"]
}

seed reach {
    make reach("trait T {\n    fn a(&self) -> u8 {\n        1\n    }\n}\n", "trait T {\n    fn a(&self) -> u8 {\n        2\n    }\n}\n") when Err("`a` is a trait's default method")
    break reach("trait T {\n    fn a(&self) -> u8;\n}\nstruct S;\nimpl T for S {\n    fn a(&self) -> u8 {\n        1\n    }\n}\n", "trait T {\n    fn a(&self) -> u8;\n}\nstruct S;\nimpl T for S {\n    fn a(&self) -> u8 {\n        2\n    }\n}\n") when Err("`a` is a trait's default method")
}

seed reach {
    make reach("trait T {\n    fn a(&self) -> u8;\n}\nstruct S;\nimpl T for S {\n    fn a(&self) -> u8 {\n        1\n    }\n}\n", "trait T {\n    fn a(&self) -> u8;\n}\nstruct S;\nimpl T for S {\n    fn a(&self) -> u8 {\n        2\n    }\n}\n") when ["64..99"]
    break reach("trait T {\n    fn a(&self) -> u8 {\n        1\n    }\n}\n", "trait T {\n    fn a(&self) -> u8 {\n        2\n    }\n}\n") when ["64..99"]
}

seed reach {
    make reach("const fn a() -> u8 {\n    1\n}\n", "const fn a() -> u8 {\n    2\n}\n") when Err("`a` is a const fn")
    break reach("fn a() -> u8 {\n    1\n}\n", "fn a() -> u8 {\n    2\n}\n") when Err("`a` is a const fn")
}

seed reach {
    make reach("async fn a() -> u8 {\n    1\n}\n", "async fn a() -> u8 {\n    2\n}\n") when Err("`a` is async")
    break reach("fn a() -> u8 {\n    1\n}\n", "fn a() -> u8 {\n    2\n}\n") when Err("`a` is async")
}

seed reach {
    make reach("fn a() -> impl Copy {\n    1\n}\n", "fn a() -> impl Copy {\n    2\n}\n") when Err("`a` returns impl Trait")
    break reach("fn a() -> u8 {\n    1\n}\n", "fn a() -> u8 {\n    2\n}\n") when Err("`a` returns impl Trait")
}

seed reach {
    make reach("#[tokio::main]\nfn a() -> u8 {\n    1\n}\n", "#[tokio::main]\nfn a() -> u8 {\n    2\n}\n") when Err("`a` sits under the attribute #[tokio::main]")
    break reach("#[allow(unused)]\nfn a() -> u8 {\n    1\n}\n", "#[allow(unused)]\nfn a() -> u8 {\n    2\n}\n") when Err("`a` sits under the attribute #[tokio::main]")
}

seed reach {
    make reach("fn a() -> u8 {\n    2\n}\n\nfn b() -> u8 {\n    3\n}\n", "fn a() -> u8 {\n    let x = 2;\n    x\n}\n\nfn b() -> u8 {\n    3\n}\n") when ["0..37", "35..62"]
    break reach("fn a() -> u8 {\n    2\n}\n\nfn b() -> u8 {\n    3\n}\n", "fn a() -> u8 {\n    let x = 2; x\n}\n\nfn b() -> u8 {\n    3\n}\n") when ["0..37", "35..62"]
}

seed reach {
    make reach("fn a() -> u8 {\n    2\n}\n\nfn b<T: Default>() -> T {\n    T::default()\n}\n", "fn a() -> u8 {\n    let x = 2;\n    x\n}\n\nfn b<T: Default>() -> T {\n    T::default()\n}\n") when Err("the edit moves the lines of `b`, which is generic")
    break reach("fn a() -> u8 {\n    2\n}\n\nfn b<T: Default>() -> T {\n    T::default()\n}\n", "fn a() -> u8 {\n    let x = 2; x\n}\n\nfn b<T: Default>() -> T {\n    T::default()\n}\n") when Err("the edit moves the lines of `b`, which is generic")
}

seed reach {
    make reach("fn b() -> u8 {\n    3\n}\n\nfn a() -> u8 {\n    2\n}\n", "fn b() -> u8 {\n    3\n}\n\nfn a() -> u8 {\n    let x = 2;\n    x\n}\n") when ["24..61"]
    break reach("fn a() -> u8 {\n    2\n}\n\nfn b() -> u8 {\n    3\n}\n", "fn a() -> u8 {\n    let x = 2;\n    x\n}\n\nfn b() -> u8 {\n    3\n}\n") when ["24..61"]
}
