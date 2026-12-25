let circles = "# circles\n\npub fn c2area(c) {\n    c * c / 12.5\n}\n\n/= c2area(5)\n"
let area = "# rooms\n\nuse circles::c2area as area\nlet c = 5\n/= area(c)\n"

seed placed_among {
    make placed_among(area, "pub mod circles\n", &[("circles", circles)]).unwrap() when ["→ 2"]
    break placed_among(area, "pub mod squares\n", &[("circles", circles)]).unwrap() when ["→ 2"]

    seed placed_among {
        make placed_among(area, "pub mod circles\npub mod broken\n", &[("circles", circles), ("broken", "# broken\n\nfn half( {\n")]).unwrap() when ["→ 2"]
        break placed_among(area, "pub mod circles\n", &[("circles", "# circles\n\npub fn c2area(c) {\n    c * missing\n}\n")]).unwrap() when ["→ 2"]
    }

    seed placed_among {
        make placed_among("# rooms\n\nuse squares::both\n/= both(5)\n", "pub mod circles\npub mod squares\n", &[("circles", circles), ("squares", "# squares\n\nuse circles::c2area\n\npub fn both(c) {\n    c2area(c) + c * c\n}\n")]).unwrap() when ["→ 27"]
        break placed_among("# rooms\n\nuse squares::both\n/= both(5)\n", "pub mod squares\n", &[("circles", circles), ("squares", "# squares\n\nuse circles::c2area\n\npub fn both(c) {\n    c2area(c) + c * c\n}\n")]).unwrap() when ["→ 27"]
    }
}

seed placed_among {
    make placed_among("# rooms\n\n## walls\n\npub fn tall(h) {\n    h * 2\n}\n\n## total\n\nuse walls::tall\n/= tall(4)\n", "", &[]).unwrap() when ["→ 8"]
    break placed_among("# rooms\n\n## walls\n\nfn tall(h) {\n    h * 2\n}\n\n## total\n\nuse walls::tall\n/= tall(4)\n", "", &[]).unwrap() when ["→ 8"]
}
