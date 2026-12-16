seed crate::manifest::staged_dependency as staged {
    make staged(false) when "absolute"
    break staged(true) when "absolute"
}
