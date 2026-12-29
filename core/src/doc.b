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
