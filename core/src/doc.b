seed classify_document {
    make map(classify_document("println!(\"hi\")"), |line| line.kind) when ["Eval"]
    break map(classify_document("println(\"hi\")"), |line| line.kind) when ["Eval"]
}
