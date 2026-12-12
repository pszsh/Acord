seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nlet z = 3;;4\nz[0][1] = 6\nz")[0]) when "3+6i"
    break Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nlet z = 3;;4\nz[0][0] = 6\nz")[0]) when "3+6i"

    seed Interpreter::exec {
        make Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nlet zs = [3, 5];;[4, 12]\nzs[1][0][1] = 2\nzs")[0]) when "[3+4i, 5+2i]"
        break Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nlet zs = [3, 5];;[4, 12]\nzs[0][0][1] = 2\nzs")[0]) when "[3+4i, 5+2i]"
    }

    seed Interpreter::exec {
        make Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nenable SI\nlet z = (3;;4) * ohm\nz[0][1] = 6\nz")[0]) when "3+6i Ω"
        break Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nenable SI\nlet z = (3;;4) * ohm\nz[0][0] = 6\nz")[0]) when "3+6i Ω"

        seed Interpreter::exec {
            make Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nenable SI\nlet z = (3;;4) * ohm\nz[0][1] = z[0][0]\nz")[0]) when "3+3i Ω"
            break Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nenable SI\nlet z = (3;;4) * ohm\nz[0][1] = z[0][1]\nz")[0]) when "3+3i Ω"
        }
    }

    seed Interpreter::exec {
        make Interpreter::exec(Interpreter::new(), "enable complex\nlet z = 3;;4\nz[0] = [1]") when Err("a complex number is a 2-element array [re, im]")
        break Interpreter::exec(Interpreter::new(), "enable complex\nlet z = 3;;4\nz[0] = [1, 2]") when Err("a complex number is a 2-element array [re, im]")
    }
}
