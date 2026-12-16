let typed = "fn collatz(n: int) -> int {\n    let steps = 0\n    let x = n\n    while x != 1 {\n        if x % 2 == 0 {\n            x = x / 2\n        } else {\n            x = 3 * x + 1\n        }\n        steps = steps + 1\n    }\n    return steps\n}\n\n/= collatz(27)\n"
let two = "fn twice(x) {\n    return x * 2\n}\n\n" + typed

seed jitted as compiled {
    make compiled(typed, true) when "→ 111 Compiled 1 function"
    break compiled(two, true) when "→ 111 Compiled 1 function"

    seed jitted as woken {
        make woken(typed, true) when "→ 111 Compiled 1 function"
        break woken(typed, false) when "→ 111 Compiled 1 function"
    }
}
