seed bump {
    let c = counter()
    let once = bump(c)
    make bump(c) when 1
    break bump(counter()) when 1
}
