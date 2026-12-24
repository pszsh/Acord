seed Interpreter::exec {
    make Interpreter::new().exec("format!(\"{:?}\", \"hi\")").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "\"hi\""
    break Interpreter::new().exec("format!(\"{}\", \"hi\")").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "\"hi\""
}

seed Interpreter::exec {
    make Interpreter::new().exec("format!(\"{} {}\", 1)").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "format!: no argument 1 for `{}`"
    break Interpreter::new().exec("format!(\"{} {}\", 1, 2)").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "format!: no argument 1 for `{}`"
}

seed Interpreter::exec {
    make Interpreter::new().exec("occurrences(\"a cold: b cold:\", \"cold:\")").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "2"
    break Interpreter::new().exec("occurrences(\"a cold: b cold\", \"cold:\")").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "2"
}

seed Interpreter::exec {
    make Interpreter::new().exec("between(\"== f as i64 ir ==\\nv0\\n== g\", \"ir ==\", \"\\n== \")").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "\nv0"
    break Interpreter::new().exec("between(\"== f as i64 ir ==\\nv0\\n\", \"ir ==\", \"\\n== \")").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "\nv0"
}
