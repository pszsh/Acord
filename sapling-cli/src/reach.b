seed called {
    make called("make shown(\"twice(2)\") when wanted.len()") when ["shown"]
    break called("make shown(\"twice(2)\") when twice(wanted)") when ["shown"]
}

seed called {
    make called("make Ring::<f32>::write(Ring::<f32>::with_capacity(4), [1]) when 1") when ["Ring::<f32>::write", "Ring::<f32>::with_capacity"]
    break called("make Ring::<f32>::write(Ring::<f32>::with_capacity, [1]) when 1") when ["Ring::<f32>::write", "Ring::<f32>::with_capacity"]
}
