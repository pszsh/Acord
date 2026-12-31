let seeds = "seed half as h {\n}\n\nseed half as again {\n}\n\nseed twice as t {\n}\n\nseed last {\n}\n"
let branch = "\nbranch [half, twice] as [h, t] {\n    make both(h(4)) == t(1)\n}\n"

let two = "seed half as h {\n}\n\nseed half as again {\n}\n"

seed lines_drawn as lines {
    make lines(&["half"], two, &[Some(true), Some(false)]) when ["..", ".|", "|x"]
    break lines(&["half"], two, &[Some(true), Some(true)]) when ["..", ".|", "|x"]

    make lines(&["half"], two, &[None, Some(true)]) when ["..", ".:", "::"]
    break lines(&["half"], two, &[None, Some(false)]) when ["..", ".:", "::"]

    seed lines_drawn as joined {
        let both = format!("{two}\nseed twice {{\n}}\n\nbranch [half, twice] as [h, t] {{\n    make both(h(4)) == t(1)\n}}\n")
        make joined(&["half", "twice", "both"], &both, &[Some(true), Some(true), Some(false), None]).last().cloned() when Some("|| xx .:".to_string())
        break joined(&["half", "twice", "both"], &both, &[Some(true), Some(true), Some(true), None]).last().cloned() when Some("|| xx .:".to_string())
    }
}

seed sketched {
    make sketched(&["half", "twice", "last"], seeds) when ["#", "o", "o", "#", "o", "#", "o"]
    break sketched(&["half", "twice", "last"], &format!("{seeds}{branch}")) when ["#", "o", "o", "#", "o", "#", "o"]

    seed sketched as joined {
        make joined(&["half", "twice", "last", "both"], &format!("{seeds}{branch}")) when ["#", "o", "o", "|#", "|o", "||#", "||o", "||#", "\\\\o"]
        break joined(&["half", "twice", "last", "both"], &format!("{seeds}{}", branch.replace("half, twice", "half, last"))) when ["#", "o", "o", "|#", "|o", "||#", "||o", "||#", "\\\\o"]
    }

    seed sketched as first_called {
        make first_called(&["half", "twice", "last", "both"], &format!("{seeds}{}", branch.replace("t(1)", "last(1)"))).len() when 9usize
        break first_called(&["half", "twice", "last", "both"], &format!("{seeds}{}", branch.replace("both(h(4)) == t(1)", "last(1) == both(h(4))"))).len() when 9usize
    }

    seed sketched as freed {
        make freed(&["half", "twice", "both", "last"], &format!("{seeds}{branch}")).last().cloned() when Some("o".to_string())
        break freed(&["half", "twice", "last", "both"], &format!("{seeds}{branch}")).last().cloned() when Some("o".to_string())
    }
}
