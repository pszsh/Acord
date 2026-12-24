seed Interpreter::exec {
    make Interpreter::new().exec("fn square(x) { x * x }\nlet root = solve!(x, square)\nroot(4)").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "2"
    break Interpreter::new().exec("fn square(x) { x * x }\nlet root = solve!(x, square)\nroot(9)").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "2"
}

seed Interpreter::exec {
    make Interpreter::new().exec("enable SI\nfn layers(n) { n * 0.24mm }\nlet count = solve!(n, layers)\ncount(10mm)").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "41.6666666667"
    break Interpreter::new().exec("enable SI\nfn layers(n) { n * 0.24mm }\nlet count = solve!(n, layers)\ncount(1mm)").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "41.6666666667"
}
