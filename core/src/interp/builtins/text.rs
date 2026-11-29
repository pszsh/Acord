use crate::interp::ast::Expr;
use crate::interp::hooks::DisplayFormat;
use crate::interp::value::Value;
use crate::interp::Interpreter;

pub(crate) fn try_call(
    interp: &mut Interpreter,
    name: &str,
    args: &[Expr],
    depth: u32,
) -> Option<Result<Value, String>> {
    match name {
        "println" | "format" => Some(formatted(interp, name, args, depth)),
        _ => None,
    }
}

fn formatted(interp: &mut Interpreter, name: &str, args: &[Expr], depth: u32) -> Result<Value, String> {
    let label = format!("{name}!");
    let Some((template, rest)) = args.split_first() else {
        return Err(format!("{label} needs a format string"));
    };
    let template = match interp.eval_expr(template, depth)? {
        Value::Str(text) => text,
        other => return Err(format!("{label} needs a format string, not {}", other.display())),
    };
    let mut values = Vec::with_capacity(rest.len());
    for arg in rest {
        values.push(interp.eval_expr(arg, depth)?);
    }
    fill(interp, &label, &template, &values).map(Value::Str)
}

fn fill(interp: &Interpreter, label: &str, template: &str, values: &[Value]) -> Result<String, String> {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut used = vec![false; values.len()];
    let mut auto = 0usize;
    let mut at = 0usize;
    while at < chars.len() {
        match chars[at] {
            '{' if chars.get(at + 1) == Some(&'{') => {
                out.push('{');
                at += 2;
            }
            '}' if chars.get(at + 1) == Some(&'}') => {
                out.push('}');
                at += 2;
            }
            '{' => {
                let close = chars[at..]
                    .iter()
                    .position(|c| *c == '}')
                    .map(|p| at + p)
                    .ok_or_else(|| format!("{label}: unclosed `{{` in the format string"))?;
                let field: String = chars[at + 1..close].iter().collect();
                let (explicit, debug) = parse_field(label, &field)?;
                let index = match explicit {
                    Some(index) => index,
                    None => {
                        let index = auto;
                        auto += 1;
                        index
                    }
                };
                let value = values.get(index).ok_or_else(|| {
                    format!("{label}: no argument {index} for `{{{field}}}`")
                })?;
                out.push_str(&shown(interp, value, debug));
                used[index] = true;
                at = close + 1;
            }
            '}' => {
                return Err(format!(
                    "{label}: `}}` alone in the format string; write `}}}}` for a brace"
                ));
            }
            c => {
                out.push(c);
                at += 1;
            }
        }
    }
    let spare: Vec<String> = used
        .iter()
        .enumerate()
        .filter(|(_, taken)| !**taken)
        .map(|(index, _)| format!("argument {}", index + 1))
        .collect();
    if !spare.is_empty() {
        return Err(format!("{label}: the format string never uses {}", spare.join(", ")));
    }
    Ok(out)
}

fn parse_field(label: &str, field: &str) -> Result<(Option<usize>, bool), String> {
    let (head, debug) = match field.strip_suffix(":?") {
        Some(head) => (head, true),
        None if field.contains(':') => {
            return Err(format!("{label}: `{{{field}}}` has an unsupported format spec"));
        }
        None => (field, false),
    };
    match head {
        "" => Ok((None, debug)),
        digits if digits.chars().all(|c| c.is_ascii_digit()) => {
            let index: usize = digits
                .parse()
                .map_err(|_| format!("{label}: no argument {digits} for `{{{field}}}`"))?;
            Ok((Some(index), debug))
        }
        _ => Err(format!("{label}: `{{{field}}}` names no argument")),
    }
}

fn shown(interp: &Interpreter, value: &Value, debug: bool) -> String {
    match (debug, value) {
        (true, Value::Str(text)) => format!("{text:?}"),
        _ => interp.display_value(value, DisplayFormat::Inline),
    }
}
