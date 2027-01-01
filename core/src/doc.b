seed classify_document {
    make classify_document("println!(\"hi\")").iter().map(|line| format!("{:?}", line.kind)).collect::<Vec<_>>() when ["Eval"]
    break classify_document("println(\"hi\")").iter().map(|line| format!("{:?}", line.kind)).collect::<Vec<_>>() when ["Eval"]
}

seed classify_document {
    make classify_document("enable dynamic").iter().map(|line| format!("{:?}", line.kind)).collect::<Vec<_>>() when ["Cordial"]
    break classify_document("enable dynamic speakers").iter().map(|line| format!("{:?}", line.kind)).collect::<Vec<_>>() when ["Cordial"]
}

seed classify_document as attributes {
    make attributes("#[derive(Debug)]").iter().map(|line| format!("{:?}", line.kind)).collect::<Vec<_>>() when ["Cordial"]
    break attributes("# [derive(Debug)]").iter().map(|line| format!("{:?}", line.kind)).collect::<Vec<_>>() when ["Cordial"]
}

seed classify_document as shapes {
    make shapes("shape Row: u32 {").iter().map(|line| format!("{:?}", line.kind)).collect::<Vec<_>>() when ["Cordial"]
    break shapes("shape and size matter").iter().map(|line| format!("{:?}", line.kind)).collect::<Vec<_>>() when ["Cordial"]
}

seed classify_document as reads {
    let as_read = |lines: Vec<ClassifiedLine>| lines.iter().map(|line| format!("{:?}", line.kind)).collect::<Vec<_>>()

    as bindings
    make as_read(bindings("let mut total = 0\nlet (a, b) = (1, 2)\nlet [re, im] = z[0]\nlet Point { x, y } = p\nlet Some(x) = found else { return }\nlet x: f64")) when ["Cordial"; 6]
    make as_read(bindings("let me know if a = b\nlet us say (a, b) = c\nlet [re, im] be z\nlet it be: we are done\nlet x be the answer\nLet mut x = 5")) when ["Markdown"; 6]
    break as_read(bindings("let mut the total be = 0")) when ["Cordial"]

    as calls
    make as_read(calls("xs.push(3)\nnames.sort()\nstd::fs::remove_file(path)\nassert_eq!(1, 1)\nvec![1, 2].iter().sum()\nxs.iter().for_each(|x| x())")) when ["Cordial"; 6]
    make as_read(calls("see xs.push(3)\nnames.sort (later)\ngoogle.com(it's good) is a site\nyes! (one of them)\ne.g.(this one)\nprintf(3)")) when ["Markdown"; 6]
    break as_read(calls("xs.push (3)")) when ["Cordial"]

    as assignments
    make as_read(assignments("*last = 3\n(a, b) = (b, a)")) when ["Cordial"; 2]
    make as_read(assignments("*this is = bold*\n(as I said) = no")) when ["Markdown"; 2]
    break as_read(assignments("*the last = 3")) when ["Cordial"]
}

seed classify_document as quotes {
    let as_read = |lines: Vec<ClassifiedLine>| lines.iter().map(|line| format!("{:?}", line.kind)).collect::<Vec<_>>()
    make as_read(quotes("```\nlet x = 1\n/= x\n```\nlet x = 1")) when ["Markdown", "Markdown", "Markdown", "Markdown", "Cordial"]
    break as_read(quotes("``\nlet x = 1\n/= x\n``\nlet x = 1")) when ["Markdown", "Markdown", "Markdown", "Markdown", "Cordial"]

    make as_read(quotes("fn a() {\n```\n}\n/= 1")) when ["Cordial", "Cordial", "Cordial", "Eval"]
    break as_read(quotes("fn a() {}\n```\n}\n/= 1")) when ["Cordial", "Cordial", "Cordial", "Eval"]
}

seed is_whole {
    make is_whole("A note :}\n\nfn half(n) {\n    n / 2\n}\n/= half(4)")
    break is_whole("A note :}\n\nfn half(n) {\n    n / 2 }\n}\n/= half(4)")

    make is_whole("let said = \"{\"")
    break is_whole("let said = {")

    make is_whole("let x = [1,\n2]\n/* { */")
    break is_whole("let x = [1,\n2\n/* { */")
}
