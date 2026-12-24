seed failures {
    let said = "running 2 tests\ntest a::fine ... ok\ntest a::broken ... FAILED\n\nfailures:\n\n---- a::broken stdout ----\n\nthread 'a::broken' panicked at src/lib.rs:9:5:\nwanted 3, got 4\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\n\nfailures:\n    a::broken\n\ntest result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n"
    make failures(said).iter().map(|(name, why)| format!("{name}: {why}")).collect::<Vec<_>>() when ["a::broken: thread 'a::broken' panicked at src/lib.rs:9:5:\nwanted 3, got 4"]
    let fine = "running 1 test\ntest a::fine ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n"
    break failures(fine).iter().map(|(name, why)| format!("{name}: {why}")).collect::<Vec<_>>() when ["a::broken: thread 'a::broken' panicked at src/lib.rs:9:5:\nwanted 3, got 4"]
}
