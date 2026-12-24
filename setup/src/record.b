let kept = "build=aaaa\nspore=true\nsapling=false\ncommand=true\nfonts=true\n"

seed parsed {
    make parsed(kept).map(|record| written(&record)).unwrap_or_default() when kept
    break parsed("build=aaaa\nspores=true\n").map(|record| written(&record)).unwrap_or_default() when kept

    seed asking {
        make asking(Some(&parsed(kept).unwrap()), "bbbb") when Asking::AllButNotes
        break asking(Some(&parsed(kept).unwrap()), "aaaa") when Asking::AllButNotes
    }
}

seed parsed {
    make parsed("build=aaaa\nspore=yes\n").err().unwrap_or_default() when "`spore` is `yes`; it takes true or false"
    break parsed("build=aaaa\nspore=true\n").err().unwrap_or_default() when "`spore` is `yes`; it takes true or false"
}
