seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "format!(\"{:?}\", \"hi\")")[0]) when "\"hi\""
    break Value::display(Interpreter::exec(Interpreter::new(), "format!(\"{}\", \"hi\")")[0]) when "\"hi\""
}

seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "format!(\"{} {}\", 1)")[0]) when Err("format!: no argument 1 for `{}`")
    break Value::display(Interpreter::exec(Interpreter::new(), "format!(\"{} {}\", 1, 2)")[0]) when Err("format!: no argument 1 for `{}`")
}

seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "occurrences(\"a cold: b cold:\", \"cold:\")")[0]) when "2"
    break Value::display(Interpreter::exec(Interpreter::new(), "occurrences(\"a cold: b cold\", \"cold:\")")[0]) when "2"
}

seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "between(\"== f as i64 clif ==\\nv0\\n== g\", \"clif ==\", \"\\n== \")")[0]) when "\nv0"
    break Value::display(Interpreter::exec(Interpreter::new(), "between(\"== f as i64 clif ==\\nv0\\n\", \"clif ==\", \"\\n== \")")[0]) when "\nv0"
}
