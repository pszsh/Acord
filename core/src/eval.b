seed evaluate_document {
    make evaluate_document("println!(\"hi\")").results.iter().map(|r| format!("{} {} {}", r.line, r.format, r.result)).collect::<Vec<_>>() when ["0 inline hi"]
    break evaluate_document("print!(\"hi\")").results.iter().map(|r| format!("{} {} {}", r.line, r.format, r.result)).collect::<Vec<_>>() when ["0 inline hi"]
}
