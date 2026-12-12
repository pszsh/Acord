seed refusals {
    let root = "sapling-cli/plots/painted-through"
    make refusals(crate::growing::plant(root, crate::read_rust_files([root]), []), Surface::scan(crate::read_rust_files([root]))) when []
    let root = "sapling-cli/plots/painted-side"
    break refusals(crate::growing::plant(root, crate::read_rust_files([root]), []), Surface::scan(crate::read_rust_files([root]))) when []

    seed refusals {
        let root = "sapling-cli/plots/painted-side"
        make refusals(crate::growing::plant(root, crate::read_rust_files([root]), []), Surface::scan(crate::read_rust_files([root]))) when ["sapling-cli/plots/painted-side/src/lib.b:1: branch [shade, tint]\nline 2: the claim calls none of the functions where `shade`, `tint` meet; the nearest are `paint`"]
        let root = "sapling-cli/plots/painted-through"
        break refusals(crate::growing::plant(root, crate::read_rust_files([root]), []), Surface::scan(crate::read_rust_files([root]))) when ["sapling-cli/plots/painted-side/src/lib.b:1: branch [shade, tint]\nline 2: the claim calls none of the functions where `shade`, `tint` meet; the nearest are `paint`"]
    }
}
