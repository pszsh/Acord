seed crate::toolchain_asked as asked {
    make asked(&["--toolchain=1".to_string()], Some("2")).unwrap_or(9) when 1
    break asked(&[], Some("2")).unwrap_or(9) when 1

    seed crate::toolchain_asked as unasked {
        make unasked(&[], None).unwrap_or(9) when 2
        break unasked(&[], Some("0")).unwrap_or(9) when 2
    }
}

seed crate::bootstrap_asked as started {
    make started(&["--spore=/home/me/spore".to_string(), "--toolchain=1".to_string()], None) when Ok(crate::Asked { level: 1u8, started_in: Some(("spore", PathBuf::from("/home/me/spore"))) })
    break started(&["--cordial=/home/me/spore".to_string(), "--toolchain=1".to_string()], None) when Ok(crate::Asked { level: 1u8, started_in: Some(("spore", PathBuf::from("/home/me/spore"))) })
}

seed crate::built_in as built {
    let clone = std::path::Path::new("/home/me/Acord")
    make built(clone, Some(std::ffi::OsStr::new("/fast/acord"))) when PathBuf::from("/fast/acord")
    break built(clone, None) when PathBuf::from("/fast/acord")

    as unnamed
    make unnamed(clone, None) when PathBuf::from("/home/me/Acord/target")
    break unnamed(clone, Some(std::ffi::OsStr::new("builds"))) when PathBuf::from("/home/me/Acord/target")
}
