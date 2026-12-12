seed evaluate_document {
    make map(evaluate_document("println!(\"hi\")").results, |r| format("{} {} {}", r.line, r.format, r.result)) when ["0 inline hi"]
    break map(evaluate_document("print!(\"hi\")").results, |r| format("{} {} {}", r.line, r.format, r.result)) when ["0 inline hi"]
}
