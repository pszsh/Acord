seed make as made {
    make made([1.0, 0.0, 0.0]).axis[0] when 1
    break made([0.0, 1.0, 0.0]).axis[0] when 1

    seed read {
        let thing = made([1.0, 0.0, 0.0])
        make read(thing, [1.0, 0.0, 0.0]) when "Along"
        break read(thing, [0.0, 1.0, 0.0]) when "Along"
    }
}
