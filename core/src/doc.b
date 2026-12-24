seed classify_document {
    make classify_document("println!(\"hi\")").iter().map(|line| format!("{:?}", line.kind)).collect::<Vec<_>>() when ["Eval"]
    break classify_document("println(\"hi\")").iter().map(|line| format!("{:?}", line.kind)).collect::<Vec<_>>() when ["Eval"]
}
