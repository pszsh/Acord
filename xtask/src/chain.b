seed fetches as missing {
    make missing("-03487e8 cordial", false, false).unwrap_or(false) when true
    break missing(" 03487e8 cordial (0.9.0)", false, false).unwrap_or(false) when true

    seed fetches as stale {
        make stale("+03487e8 cordial (0.9.0)", false, false).unwrap_or(false) when true
        break stale("+03487e8 cordial (0.9.0)", true, false).unwrap_or(false) when true

        seed fetches as edited {
            make edited("+03487e8 cordial (0.9.0)", true, true)
            break edited("+03487e8 cordial (0.9.0)", false, true)
        }
    }
}

seed hash_of as hashed {
    make hashed(b"abc") when "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    break hashed(b"abd") when "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
}
