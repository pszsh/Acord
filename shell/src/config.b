seed Config::tests_inline as inline {
    let kept = |data: &[(&str, &str)]| Config { path: PathBuf::new(), data: data.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect() }
    make inline(&kept(&[]))
    break inline(&kept(&[("saplingTestsInline", "false")]))
}
