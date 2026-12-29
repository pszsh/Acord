seed crate::toolchain_asked as asked {
    make asked(&["--toolchain=1".to_string()], Some("2")).unwrap_or(9) when 1
    break asked(&[], Some("2")).unwrap_or(9) when 1

    seed crate::toolchain_asked as unasked {
        make unasked(&[], None).unwrap_or(9) when 2
        break unasked(&[], Some("0")).unwrap_or(9) when 2
    }
}
