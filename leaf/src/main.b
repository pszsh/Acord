seed entry {
    make entry("`a`", "first\nsecond") when "    - `a`: first\n      second\n"
    break entry("`a`", "first second") when "    - `a`: first\n      second\n"
}

seed described {
    make described("Adds.\n\n# Arguments\n\n* `a` - first\n", 2) when "Adds.\n\n- Arguments\n    - `a`: first"
    break described("Adds.\n\n# Examples\n\n* `a` - first\n", 2) when "Adds.\n\n- Arguments\n    - `a`: first"

    seed described as says {
        make says("```\n# Arguments\n```", 2) when "```\n# Arguments\n```"
        break says("# Arguments\n\nNone.", 2) when "# Arguments\n\nNone."
    }

    seed described as says {
        make says("# Arguments\n\n* `a` - first\n  and more\n* `b` - second", 2) when "- Arguments\n    - `a`: first\n      and more\n    - `b`: second"
        break says("# Arguments\n\n* `a` - first\n\n# Returns\n\n* `b` - second", 2) when "- Arguments\n    - `a`: first\n      and more\n    - `b`: second"
    }
}

seed written {
    make written(r#"{"root": 0, "index": {"0": {"name": "top", "docs": "Hi.", "inner": {"module": {"items": []}}}}}"#).unwrap_or_default() when [("top".to_string(), "# top\n\nHi.\n".to_string())]
    break written(r#"{"root": 1, "index": {"0": {"name": "top", "docs": "Hi.", "inner": {"module": {"items": []}}}}}"#).unwrap_or_default() when [("top".to_string(), "# top\n\nHi.\n".to_string())]

    seed written as pages {
        make pages(r#"{"root": 0, "index": {"0": {"name": "top", "docs": "", "inner": {"module": {"items": [1]}}}, "1": {"name": "low", "docs": "Under.", "inner": {"module": {"items": []}}}}}"#).unwrap_or_default().len() when 2
        break pages(r#"{"root": 0, "index": {"0": {"name": "top", "docs": "", "inner": {"module": {"items": [1]}}}, "1": {"name": "low", "docs": "Under.", "inner": {"struct": {}}}}}"#).unwrap_or_default().len() when 2
    }

    seed written as shapes {
        make shapes(r#"{"root": 0, "index": {"0": {"name": "top", "docs": "", "inner": {"module": {"items": [1]}}}, "1": {"name": "Word", "docs": "", "attrs": [{"other": "shape Word: u8 {\n    { low: u1 = 0, rest: u7 }\n}"}], "inner": {"enum": {"variants": [2]}}}, "2": {"name": "1", "docs": "", "inner": {"variant": {"kind": {"struct": {"fields": [3]}}}}}, "3": {"name": "rest", "docs": "What is left.", "inner": {"struct_field": {"primitive": "u8"}}}}}"#).unwrap_or_default() when [("top".to_string(), "# top\n\n## Shapes\n\n### Word\n\n```rust\nshape Word: u8 {\n    { low: u1 = 0, rest: u7 }\n}\n```\n\n- Arrangements\n    - `{ low: u1 = 0, rest: u7 }`: `rest`: What is left.\n".to_string())]
        break shapes(r#"{"root": 0, "index": {"0": {"name": "top", "docs": "", "inner": {"module": {"items": [1]}}}, "1": {"name": "Word", "docs": "", "attrs": [], "inner": {"enum": {"variants": [2]}}}, "2": {"name": "1", "docs": "", "inner": {"variant": {"kind": {"struct": {"fields": [3]}}}}}, "3": {"name": "rest", "docs": "What is left.", "inner": {"struct_field": {"primitive": "u8"}}}}}"#).unwrap_or_default() when [("top".to_string(), "# top\n\n## Shapes\n\n### Word\n\n```rust\nshape Word: u8 {\n    { low: u1 = 0, rest: u7 }\n}\n```\n\n- Arrangements\n    - `{ low: u1 = 0, rest: u7 }`: `rest`: What is left.\n".to_string())]
    }
}
