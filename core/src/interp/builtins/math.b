seed Interpreter::exec {
    make Interpreter::new().exec("enable complex\nlet zs = [3, 5];;[4, 12]\nabs(zs)").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "[5, 13]"
    break Interpreter::new().exec("enable complex\nabs([3, 5])").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "[5, 13]"
}

seed Interpreter::exec {
    make Interpreter::new().exec("enable complex\nhypot(5)").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "hypot() expects 2 arguments (or 1 complex number)"
    break Interpreter::new().exec("enable complex\nhypot(3;;4)").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "hypot() expects 2 arguments (or 1 complex number)"
}
