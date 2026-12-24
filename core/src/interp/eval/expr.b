seed Interpreter::exec {
    make Interpreter::new().exec("enable complex\nlet z = 3;;4\nlen(z[0])").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "2"
    break Interpreter::new().exec("enable complex\nlet z = [3];;[4]\nlen(z[0])").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "2"
}

seed Interpreter::exec {
    make Interpreter::new().exec("enable complex\nenable SI\nlet z = (3;;4) * ohm\nz[0][1]").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "4Ω"
    break Interpreter::new().exec("enable complex\nenable SI\nlet z = 3;;4\nz[0][1]").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "4Ω"
}

seed Interpreter::exec {
    make Interpreter::new().exec("true[0]").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "cannot index bool with number"
    break Interpreter::new().exec("true[0.5]").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "cannot index bool with number"
}
