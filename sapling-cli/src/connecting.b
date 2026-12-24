seed refusals {
    let files = crate::read_rust_files(&["plots/painted-through"]).unwrap()
    make refusals(&crate::growing::plant(Path::new("plots/painted-through"), &files, None).unwrap(), &Surface::scan(&files).unwrap()).len() when 0
    let files = crate::read_rust_files(&["plots/painted-side"]).unwrap()
    break refusals(&crate::growing::plant(Path::new("plots/painted-side"), &files, None).unwrap(), &Surface::scan(&files).unwrap()).len() when 0

    seed refusals {
        let files = crate::read_rust_files(&["plots/painted-side"]).unwrap()
        make refusals(&crate::growing::plant(Path::new("plots/painted-side"), &files, None).unwrap(), &Surface::scan(&files).unwrap()) when ["plots/painted-side/src/lib.b:1: branch [shade, tint]\nline 2: the claim calls none of the functions where `shade`, `tint` meet; the nearest are `paint`"]
        let files = crate::read_rust_files(&["plots/painted-through"]).unwrap()
        break refusals(&crate::growing::plant(Path::new("plots/painted-through"), &files, None).unwrap(), &Surface::scan(&files).unwrap()) when ["plots/painted-side/src/lib.b:1: branch [shade, tint]\nline 2: the claim calls none of the functions where `shade`, `tint` meet; the nearest are `paint`"]
    }
}
