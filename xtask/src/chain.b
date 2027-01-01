seed fetches as missing {
    make missing("-03487e8 cordial", false, false).unwrap_or(false) when true
    break missing(" 03487e8 cordial (0.9.0)", false, false).unwrap_or(false) when true

    seed fetches as stale {
        make stale("+03487e8 cordial (0.9.0)", false, false).unwrap_or(false) when true
        break stale("+03487e8 cordial (0.9.0)", true, false).unwrap_or(false) when true

        seed fetches as edited {
            make edited("+03487e8 cordial (0.9.0)", true, true)
            break edited("+03487e8 cordial (0.9.0)", false, true)
        }
    }
}

seed built_for as published {
    let name = |built: Option<&Binaries>| built.map_or("none", |built| built.spore.name)
    make name(published(crate::release::BINARIES, "windows", "x86_64")) when "spore-0.9.2-windows-x86_64.tar.gz"
    break name(published(crate::release::BINARIES, "windows", "aarch64")) when "spore-0.9.2-windows-x86_64.tar.gz"
}

seed hash_of as hashed {
    make hashed(b"abc") when "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    break hashed(b"abd") when "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
}

seed catches_up {
    let clone = |branch, is_edited, ahead: u32, behind: u32| Clone { branch, is_edited, ahead, behind }
    make catches_up(&clone("main", false, 0u32, 3u32)).unwrap_or(false)
    break catches_up(&clone("main", false, 0u32, 0u32)).unwrap_or(false)

    make catches_up(&clone("main", true, 0u32, 3u32)).err().unwrap_or_default() when "This clone has edits in it, so it stays 3 commits behind and is built as it is."
    break catches_up(&clone("main", false, 2u32, 3u32)).err().unwrap_or_default() when "This clone has edits in it, so it stays 3 commits behind and is built as it is."

    make catches_up(&clone("HEAD", false, 0u32, 3u32)).err().unwrap_or_default() when "This clone is on a commit of its own, not on a branch, so that commit is what gets built."
    break catches_up(&clone("main", false, 0u32, 3u32)).err().unwrap_or_default() when "This clone is on a commit of its own, not on a branch, so that commit is what gets built."
}

seed is_anothers as anothers {
    make anothers(Some("0.9.0-patch1_cargo-spore"), "/home/me/Acord/cordial")
    break anothers(Some("/home/me/Acord/cordial"), "/home/me/Acord/cordial")
}

seed claimed {
    let folder = std::env::temp_dir().join(format!("acord-claimed-{}", std::process::id()))
    let made = |owner: &str| {
        claimed(&folder, owner).ok()?
        std::fs::create_dir_all(folder.join("cache")).ok()?
        std::fs::write(folder.join("cache").join("llvm"), "").ok()?
        std::fs::write(folder.join("rustc"), "").ok()
    }
    let left = || (folder.join("rustc").exists(), folder.join("cache").join("llvm").exists())
    made("patch1")
    make claimed(&folder, "main").map(|()| left()).unwrap_or((true, false)) when (false, true)
    made("main")
    break claimed(&folder, "main").map(|()| left()).unwrap_or((true, false)) when (false, true)
}
