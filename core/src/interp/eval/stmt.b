seed Interpreter::exec {
    make Interpreter::new().exec("enable complex\nlet z = 3;;4\nz[0][1] = 6\nz").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "3+6i"
    break Interpreter::new().exec("enable complex\nlet z = 3;;4\nz[0][0] = 6\nz").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "3+6i"

    seed Interpreter::exec {
        make Interpreter::new().exec("enable complex\nlet zs = [3, 5];;[4, 12]\nzs[1][0][1] = 2\nzs").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "[3+4i, 5+2i]"
        break Interpreter::new().exec("enable complex\nlet zs = [3, 5];;[4, 12]\nzs[0][0][1] = 2\nzs").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "[3+4i, 5+2i]"
    }

    seed Interpreter::exec {
        make Interpreter::new().exec("enable complex\nenable SI\nlet z = (3;;4) * ohm\nz[0][1] = 6\nz").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "3+6i Ω"
        break Interpreter::new().exec("enable complex\nenable SI\nlet z = (3;;4) * ohm\nz[0][0] = 6\nz").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "3+6i Ω"

        seed Interpreter::exec {
            make Interpreter::new().exec("enable complex\nenable SI\nlet z = (3;;4) * ohm\nz[0][1] = z[0][0]\nz").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "3+3i Ω"
            break Interpreter::new().exec("enable complex\nenable SI\nlet z = (3;;4) * ohm\nz[0][1] = z[0][1]\nz").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "3+3i Ω"
        }
    }

    seed Interpreter::exec {
        make Interpreter::new().exec("enable complex\nlet z = 3;;4\nz[0] = [1]").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "a complex number is a 2-element array [re, im]"
        break Interpreter::new().exec("enable complex\nlet z = 3;;4\nz[0] = [1, 2]").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "a complex number is a 2-element array [re, im]"
    }
}
