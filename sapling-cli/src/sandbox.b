seed crate::sandbox::taken as taken {
    let first = taken("/tmp/sapling-held/plot.b")
    make len(taken("/tmp/sapling-held/plot.b")) when 0
    break len(taken("/tmp/sapling-held/other.b")) when 0
}

seed crate::sandbox::arrived as arrived {
    make arrived("uv.lock", false) when "kept"
    break arrived("target/uv.lock", false) when "kept"
}

seed crate::sandbox::arrived as arrived {
    make arrived("examples", true) when "link to winit/examples"
    break arrived("node_modules", true) when "link to winit/examples"
}
