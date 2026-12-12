let kept = "build=aaaa\nspore=true\nsapling=false\ncommand=true\nfonts=true\n"

seed parsed {
    make written(parsed(kept)) when kept
    break written(parsed("build=aaaa\nspores=true\n")) when kept

    seed asking {
        make asking([parsed(kept)], "bbbb") when "AllButNotes"
        break asking([parsed(kept)], "aaaa") when "AllButNotes"
    }
}

seed parsed {
    make parsed("build=aaaa\nspore=yes\n") when Err("`spore` is `yes`; it takes true or false")
    break parsed("build=aaaa\nspore=true\n") when Err("`spore` is `yes`; it takes true or false")
}
