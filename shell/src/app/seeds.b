seed runs_again as again {
    make again(Some(1u64), 2u64, false)
    break again(Some(1u64), 1u64, false)

    make again(None, 1u64, true)
    break again(Some(1u64), 2u64, true)
}
