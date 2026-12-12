seed bump {
    let c = counter()
    let once = bump(c)
    make bump(c) when 2
    break bump(counter()) when 2
}
