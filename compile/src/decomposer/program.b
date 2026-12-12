seed run_cord {
    make run_cord(Interpreter::new(), "fn f() {\n    let a = = 1\n}\n/= f()") when Err("line 2: unexpected token: `=`")
    break run_cord(Interpreter::new(), "fn f() { let a = = 1\n}\n/= f()") when Err("line 2: unexpected token: `=`")
}
