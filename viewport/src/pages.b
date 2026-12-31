let read = r#"[{"items": [
    {"kind": "fn", "name": "half", "line": 4, "visibility": "pub", "params": [{"name": "n", "ty": "n"}, {"name": "by", "ty": "&[f64; 2]"}], "returns": null, "body": [{"call": "sqrt", "on": "n"}]},
    {"kind": "fn", "name": "twice", "line": 9, "visibility": "", "params": [], "returns": null, "body": [{"call": "half", "on": null}, {"item": {"call": "half", "on": null}}]}
]}]"#
let documented = r#"{"index": {
    "1": {"name": "half", "span": {"filename": "src/a.a", "begin": [4, 1]}, "docs": "cut in two\n\nevenly\n\n# Arguments\n\n* `n` - what to cut\n\n# Returns\n\none part", "inner": {"function": {"sig": {"inputs": [["n", {"resolved_path": {"path": "std::Complex", "args": {"angle_bracketed": {"args": [{"type": {"primitive": "f64"}}]}}}}]], "output": {"tuple": [{"primitive": "f64"}, {"borrowed_ref": {"is_mutable": true, "type": {"slice": {"primitive": "u8"}}}}]}}}}},
    "2": {"name": "twice", "span": {"filename": "src/a.a", "begin": [9, 1]}, "docs": null, "inner": {"function": {"sig": {"inputs": [], "output": null}}}}
}}"#
let named = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<String>>()
let rows = [["n".to_string(), "Complex<f64>".to_string(), "what to cut".to_string()], ["by".to_string(), "&[f64; 2]".to_string(), String::new()]]
let half = ("pub fn half(n, by) -> (f64, &mut [u8])".to_string(), "cut in two\n\nevenly".to_string(), rows.to_vec(), "one part".to_string())

seed told {
    make told(documented, read, "/b/src/a.a") when [half.clone(), ("fn twice()".to_string(), String::new(), Vec::new(), String::new())]
    break told(&documented.replace("[4, 1]", "[5, 1]"), read, "/b/src/a.a") when [half.clone(), ("fn twice()".to_string(), String::new(), Vec::new(), String::new())]

    make told(documented, read, "/b/src/aa.a")[0].0.clone() when "pub fn half(n, by) -> any"
    break told(documented, read, "src/a.a")[0].0.clone() when "pub fn half(n, by) -> any"
}

seed calls {
    make calls(read) when [("half".to_string(), named(&[]), named(&["twice"])), ("twice".to_string(), named(&["half"]), named(&[]))]
    break calls(&read.replace("\"call\": \"half\"", "\"call\": \"sqrt\"")) when [("half".to_string(), named(&[]), named(&["twice"])), ("twice".to_string(), named(&["half"]), named(&[]))]
}

seed kept {
    make kept(documented, read, "src/a.a", &read.replace("\"line\": 4", "\"line\": 6")) when ["pub fn half(n, by) -> (f64, &mut [u8])", "fn twice()"]
    break kept(documented, read, "src/a.a", &read.replace("half", "third")) when ["pub fn half(n, by) -> (f64, &mut [u8])", "fn twice()"]
}
