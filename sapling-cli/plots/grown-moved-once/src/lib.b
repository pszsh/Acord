seed spend {
    let t = token()
    let first = token()
    make spend(t) when Err("this crate object was moved into an earlier call")
    break spend(token()) when Err("this crate object was moved into an earlier call")
}
