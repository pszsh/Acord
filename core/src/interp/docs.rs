use std::collections::BTreeMap;
use std::rc::Rc;

use super::ast::{Doc, Stmt};
use super::compiled::CompiledTypes;
use super::value::Value;
use super::Interpreter;
use crate::docgen::{implementations_spans, FnShape, ItemDoc, ItemKind, MemberDoc, ModuleDoc, PageSpan};

const ROW_HEADER: [&str; 4] = ["kind", "name", "signature", "doc"];

fn kind_word(item: &ItemDoc) -> &'static str {
    match item.kind {
        ItemKind::Struct => "struct",
        ItemKind::Enum => "enum",
        ItemKind::Trait => "trait",
        ItemKind::Function => "function",
        ItemKind::Method => "method",
    }
}

fn module_rows(module: &ModuleDoc) -> Value {
    let header = Value::Array(ROW_HEADER.iter().map(|h| Value::Str(h.to_string())).collect());
    let rows = module.items.iter().map(|item| {
        Value::Array(vec![
            Value::Str(kind_word(item).to_string()),
            Value::Str(item.name.clone()),
            Value::Str(item.signature.clone()),
            Value::Str(item.doc.clone().unwrap_or_default()),
        ])
    });
    Value::Array(std::iter::once(header).chain(rows).collect())
}

fn module_tree(module: &ModuleDoc) -> Value {
    let mut items = BTreeMap::new();
    for item in &module.items {
        let mut fields = BTreeMap::new();
        fields.insert("kind".to_string(), Value::Str(kind_word(item).to_string()));
        fields.insert("signature".to_string(), Value::Str(item.signature.clone()));
        if let Some(doc) = &item.doc {
            fields.insert("doc".to_string(), Value::Str(doc.clone()));
        }
        items.insert(item.name.clone(), Value::Struct(Rc::new(fields)));
    }
    Value::Struct(Rc::new(items))
}

impl Interpreter {
    pub(crate) fn record_doc(&mut self, key: String, doc: &Doc) {
        match doc.is_empty() {
            true => {
                self.docs.remove(&key);
            }
            false => {
                self.docs.insert(key, doc.clone());
            }
        }
    }

    pub(crate) fn record_visibility(&mut self, key: String, public: bool) {
        match public {
            true => self.public.insert(key),
            false => self.public.remove(&key),
        };
    }

    pub(crate) fn record_impl(&mut self, trait_name: &str, type_name: &str) {
        let types = self.trait_impls.entry(trait_name.to_string()).or_default();
        if !types.iter().any(|t| t == type_name) {
            types.push(type_name.to_string());
        }
    }

    pub(crate) fn record_module_doc(&mut self, segments: &[&str], source: &str) {
        let path = segments.join("::");
        if let Ok(docs) = crate::docgen::module_docs(self, &path, source) {
            self.module_docs.insert(path, docs);
        }
    }

    pub fn doc_value(&self, term: &str, format: &super::EvalFormat) -> Option<Value> {
        let module = self.module_docs.get(term);
        match (module, format) {
            (Some(m), super::EvalFormat::Table) => Some(module_rows(m)),
            (Some(m), super::EvalFormat::Tree) => Some(module_tree(m)),
            _ => self.doc(term).map(Value::Str),
        }
    }

    /// help page for a term from an enable, a user item, a module, or builtin and extension text.
    pub fn doc(&self, term: &str) -> Option<String> {
        if let Some(page) = self.enable_page(term) {
            return Some(page);
        }
        if let Some(item) = self.user_item(term) {
            return Some(item.to_page());
        }
        if let Some(module) = self.module_docs.get(term) {
            return Some(module.to_markdown());
        }
        let parts: Vec<String> = builtin_doc(term)
            .map(str::to_string)
            .into_iter()
            .chain(self.extended.docs.get(term).into_iter().flatten().cloned())
            .collect();
        match parts.is_empty() {
            false => Some(parts.join("\n\n")),
            true => self.implementations(term),
        }
    }

    pub fn page_parts(&self, term: &str) -> Option<Vec<PageSpan>> {
        if let Some(item) = self.user_item(term) {
            return Some(item.page_spans());
        }
        self.implementations_parts(term)
    }

    fn implementations(&self, method: &str) -> Option<String> {
        self.implementations_parts(method).map(|parts| parts.into_iter().map(|span| span.text).collect())
    }

    fn implementations_parts(&self, method: &str) -> Option<Vec<PageSpan>> {
        let mut owners: Vec<&String> =
            self.methods.keys().filter(|(_, name)| name == method).map(|(owner, _)| owner).collect();
        owners.sort();
        let items: Vec<ItemDoc> = owners.iter().filter_map(|owner| self.user_item(&format!("{owner}::{method}"))).collect();
        (!items.is_empty()).then(|| implementations_spans(method, &items))
    }

    fn user_item(&self, term: &str) -> Option<ItemDoc> {
        let undocumented = Doc::default();
        let doc = self.docs.get(term).unwrap_or(&undocumented);
        let public = self.public.contains(term);
        let compiled = self.compiled_types(term);
        if let Some(f) = self.fns.get(term) {
            let shape =
                FnShape { params: &f.params, return_type: f.return_type.as_deref(), body: &f.body, doc, public, owner: None };
            let mut item = ItemDoc::function(ItemKind::Function, term, term, shape, &compiled);
            if let Some(runs) = self.compiled.as_ref().map(|dispatch| dispatch.runs(self, term)) {
                item.doc = Some(item.doc.map_or(runs.clone(), |text| format!("{text}\n\n{runs}")));
            }
            return Some(item);
        }
        if self.solved_fns.contains_key(term) {
            let form = self.solved_form(term).ok()?;
            let params: Vec<(String, Option<String>)> = form.params.iter().map(|p| (p.clone(), None)).collect();
            let signature = format!("fn {}({}) -> number", term, typed_list(&params));
            let mut item =
                ItemDoc::bare(ItemKind::Function, term, signature, doc, crate::docgen::members_of(&params, doc));
            item.source = self.solved_source(term, &form).ok();
            item.doc = Some(solved_note(&form, doc.text.as_deref()));
            item.returns =
                Some(MemberDoc { name: String::new(), ty: Some("number".to_string()), compiled: None, doc: None });
            return Some(item);
        }
        if let Some(fields) = self.structs.get(term) {
            return Some(ItemDoc::structure(term, fields, doc, public));
        }
        if let Some(variants) = self.enums.get(term) {
            return Some(ItemDoc::variants(term, variants, doc, public));
        }
        if let Some(methods) = self.traits.get(term) {
            let mut item = ItemDoc::trait_of(term, methods, doc, public);
            item.implementors = self.trait_impls.get(term).cloned().unwrap_or_default();
            return Some(item);
        }
        let (type_name, method) = term.split_once("::")?;
        let f = self.methods.get(&(type_name.to_string(), method.to_string()))?;
        let shape = FnShape {
            params: &f.params,
            return_type: f.return_type.as_deref(),
            body: &f.body,
            doc,
            public,
            owner: Some(type_name),
        };
        Some(ItemDoc::function(ItemKind::Method, term, method, shape, &compiled))
    }

    fn compiled_types(&self, name: &str) -> Vec<CompiledTypes> {
        self.compiled.as_ref().map(|dispatch| dispatch.compiled_types(self, name)).unwrap_or_default()
    }
}

fn solved_note(form: &super::unparse::SolvedForm, written: Option<&str>) -> String {
    let how = format!("`{}` solved for `{}`, by Newton's method on each call.", form.source_fn, form.solve_var);
    match written {
        Some(text) => format!("{text}\n\n{how}"),
        None => how,
    }
}

pub(crate) fn struct_signature(name: &str, fields: &[(String, Option<String>)]) -> String {
    match fields.is_empty() {
        true => format!("Struct {name} {{}}"),
        false => format!("Struct {} {{ {} }}", name, typed_list(fields)),
    }
}

pub(crate) fn enum_signature(name: &str, variants: &[String]) -> String {
    match variants.is_empty() {
        true => format!("enum {name} {{}}"),
        false => format!("enum {} {{ {} }}", name, variants.join(", ")),
    }
}

pub(crate) fn trait_signature(name: &str, methods: &[String]) -> String {
    let listed: Vec<String> = methods.iter().map(|m| format!("fn {m}")).collect();
    match listed.is_empty() {
        true => format!("trait {name} {{}}"),
        false => format!("trait {} {{ {} }}", name, listed.join(", ")),
    }
}

pub fn inner_doc(source: &str) -> Option<String> {
    let lines: Vec<&str> = source
        .lines()
        .map(str::trim)
        .skip_while(|l| l.is_empty())
        .map_while(|l| l.strip_prefix("//!"))
        .map(|rest| rest.strip_prefix(' ').unwrap_or(rest).trim_end())
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

pub(crate) fn signature_of(
    name: &str,
    params: &[(String, Option<String>)],
    return_type: Option<&str>,
    body: &[Stmt],
) -> String {
    format!("fn {}({}) -> {}", name, typed_list(params), return_kind(return_type, body))
}

fn typed_list(members: &[(String, Option<String>)]) -> String {
    members
        .iter()
        .map(|(name, ty)| match ty {
            Some(t) => format!("{name}: {t}"),
            None => name.clone(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn return_kind(return_type: Option<&str>, body: &[Stmt]) -> String {
    match return_type {
        Some(t) => t.to_string(),
        None if hands_back(body) => "value".to_string(),
        None => "void".to_string(),
    }
}

pub(crate) fn member_list(members: &[(String, Option<String>)], doc: Option<&Doc>) -> String {
    members
        .iter()
        .map(|(name, ty)| {
            let typed = match ty {
                Some(t) => format!("{name}: {t}"),
                None => name.clone(),
            };
            match doc.and_then(|d| d.member(name)) {
                Some(text) => format!("{typed} {}", inline_doc(text)),
                None => typed,
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn inline_doc(text: &str) -> String {
    match text.contains('\n') {
        true => format!("\\\\\\ {text} \\\\\\"),
        false => format!("\\\\ {text} \\\\"),
    }
}

fn hands_back(body: &[Stmt]) -> bool {
    tail_hands_back(body) || body.iter().any(returns_a_value)
}

fn tail_hands_back(body: &[Stmt]) -> bool {
    match body.last() {
        Some(Stmt::ExprStmt(_)) => true,
        Some(Stmt::IfElse(_, then, Some(other))) => tail_hands_back(then) || tail_hands_back(other),
        _ => false,
    }
}

fn returns_a_value(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Return(_) => true,
        Stmt::While(_, body) | Stmt::ForLoop(_, _, body) => body.iter().any(returns_a_value),
        Stmt::IfElse(_, then, other) => {
            then.iter().any(returns_a_value)
                || other.as_deref().is_some_and(|o| o.iter().any(returns_a_value))
        }
        _ => false,
    }
}

pub(crate) fn builtin_doc(term: &str) -> Option<&'static str> {
    Some(match term {
        "let" => "Binding. Names a value: `let x = 5`, or with a type: `let x: int = 5`",
        "fn" => "Function definition. Declares a named function: `fn name(a, b: int) -> int { a + b }`",
        "if" => "Conditional. Runs the block whose condition holds: `if x > 0 { ... } else { ... }`. As a value it is the last line of the branch taken, and needs an `else`: `let s = if x < 0 { -1 } else { 1 }`",
        "else" => "Alternative branch of an `if`: `if c { ... } else { ... }`",
        "while" => "Loop. Repeats the block while the condition holds: `while i < 10 { i = i + 1 }`",
        "for" => "Loop. Runs the block once per element: `for x in [1, 2, 3] { ... }`",
        "in" => "Names the array a `for` loop walks: `for x in xs { ... }`",
        "return" => "Leaves the function with a value: `return x`",
        "use" => "Import. Loads a module: `use geometry::*`",
        "enable" => "Directive. Turns part of the language on: `enable spice`, `enable f64`",
        "disable" => "Directive. Turns part of the language off: `disable i64`",
        "Struct" => "Struct declaration. Names a record type and its fields: `Struct Point { x, y: int }`",
        "enum" => "Enum declaration. Names a type and its variants: `enum Color { Red, Green, Blue }`. A variant is a value: `Color::Red`",
        "trait" => "Trait declaration. Names the methods a type must provide: `trait Shape { fn area(self) }`",
        "impl" => "Implementation. Attaches methods to a type: `impl Point { fn len(self) { ... } }`, `impl Shape for Point { ... }`",
        "self" => "The value a method was called on: `fn len(self) { self.x }`",
        "is" => "Type check. True when the value has the type: `x is int`",
        "and" | "&&" => "Logical and. True when both sides are: `a and b`, `a && b`",
        "or" | "||" => "Logical or. True when either side is: `a or b`, `a || b`",
        "not" => "Logical not. Flips a truth value: `not a`, `!a`",
        "!" => "Logical not. Flips a truth value: `not a`, `!a`. On a line ending in `;`, Rust's: flips every bit of a whole number, `!5;` is -6",
        "where" => "Inverse definition. Solves a function for one of its inputs: `let inv(out, b) = x where f(x, b) = out`",
        "solve" | "solve!" => "Inverse by Newton's method. Finds the input that brings `f` to a target: `let g = solve!(x, f)`, then `g(target)`",
        "spit" => "Source text. Writes a value or definition back as Cordial: `x.spit()`",
        "cord" => "Builtin namespace. Reaches a builtin past a user definition of the same name: `cord::sqrt(2)`, `cord::pi`",

        "+" => "Sum operator. Adds b to a, or joins strings: `a + b`",
        "-" => "Difference operator. Subtracts b from a: `a - b`",
        "*" => "Product operator. Multiplies a by b: `a * b`",
        "/" => "Quotient operator. Divides a by b: `a / b`",
        "%" => "Remainder operator. Remainder of a divided by b: `a % b`",
        "^" => "Power operator. Raises a to the power b: `a ^ b`",
        "==" => "Equality. True when a equals b: `a == b`",
        "!=" => "Inequality. True when a differs from b: `a != b`",
        "<" => "Less than. True when a is below b: `a < b`",
        ">" => "Greater than. True when a is above b: `a > b`",
        "<=" => "At most. True when a is below or equal to b: `a <= b`",
        ">=" => "At least. True when a is above or equal to b: `a >= b`",
        "=" => "Assignment. Gives a name a new value: `x = 5`",
        ".." => "Range. Whole numbers from a up to, not including, b: `0..5`",
        ";;" => "Complex pair. Real and imaginary parts: `1;;6` is 1+6i; three or more operands make an array",
        ";" => "Statement end. Optional; separates statements on one line: `let a = 1; let b = 2`",
        "~" => "Strip operator. Turns true and false into 1 and 0: `~flag`",
        "->" => "Return type. Declares what a function hands back: `fn f(x) -> int { ... }`",
        ":" => "Type annotation. Declares a type: `let x: int = 5`, `fn f(x: int)`",
        "::" => "Path. Reaches into a module or type: `Point::new(1, 2)`, `cord::pi`",
        "." => "Member access. Reads a field or calls a method: `p.x`, `xs.map(f)`",
        "|" => "Closure. An unnamed function: `|x| x * 2`. Between two values, bitwise or: `a | b`",
        "&" => "Bitwise and. Keeps each bit set in both: `a & 255`",
        "xor" => "Bitwise exclusive or. Sets each bit set in exactly one side: `a xor b`",
        "<<" => "Left shift. Moves the bits of a up by b places, doubling it b times: `a << 3`",
        ">>" => "Right shift. Moves the bits of a down by b places, rounding toward negative infinity: `a >> 3`",
        "@" => "Table reference. Reads a table, cell or range: `@Table`, `@Table:A1`, `@Table:A1:B3`",
        "//" => "Comment. The rest of the line is ignored: `// note`",
        "/*" => "Block comment. Runs to the matching `*/`, across lines: `/* note */`",
        "///" => "Doc comment. Documents the definition below it, in Markdown: `/// Adds two numbers.`",
        "//!" => "Inner doc comment. Documents the module it opens, in Markdown: `//! Geometry helpers.`",
        "//*" => "Block doc comment. Documents the definition below it, across lines: `//* Adds two numbers. *//`",
        "\\\\" => "Inline doc. Documents the parameter, field or binding it follows, closed on the same line: `fn f(n \\\\ count \\\\)`",
        "\\\\\\" => "Multi-line inline doc. Documents the parameter, field or binding it follows, across lines: `\\\\\\ count \\\\\\`",
        "/=" => "Evaluate. Shows a value inline: `/= x + 1`",
        "/=|" => "Evaluate as a table: `/=| rows`",
        "/=\\" => "Evaluate as a tree: `/=\\ data`",

        "int" => "Integer type. Whole numbers: `let n: int = 3`",
        "float" => "Float type. 64-bit floating point: `let x: float = 1.5`",
        "number" => "Number type. Any float or exact number: `x is number`",
        "bigint" => "Big integer type. Exact whole numbers of any size: `let n: bigint = 12`",
        "bool" => "Boolean type. `true` or `false`: `x is bool`",
        "str" => "String type. Text in double quotes: `let s: str = \"hi\"`",
        "array" => "Array type. An ordered list: `let xs: array = [1, 2]`",
        "struct" => "Record type. Named fields: `let p = {x: 1, y: 2}`",
        "void" => "Void type. No value; what a function hands back when it returns nothing",

        "spice" => "Directive. Turns on unit literals such as `10k` and `1nF`, and shows numbers with metric prefixes: `enable spice`",
        "dashu" | "bignum" => "Directive. Turns on exact numbers: rationals, reals and complex: `enable bignum`",
        "SI" | "si" | "metric" => "Directive. Turns on SI unit names such as `mm` and `kg`: `enable SI`",
        "scinote" | "enote" => "Directive. Shows every number in scientific notation: `enable scinote`",

        "ring" => "Ring buffer. A fixed-size queue that drops its oldest item when full; needs `enable ring`: `ring(8)`",
        "peek" => "Ring contents oldest to newest, or the newest n: `peek(r)`, `peek(r, n)`",
        "history" => "Ring contents oldest to newest, or the newest n: `history(r)`, `history(r, n)`",

        _ => return builtin_fn_doc(&term.to_ascii_lowercase()),
    })
}

fn builtin_fn_doc(name: &str) -> Option<&'static str> {
    Some(match name {
        "abs" => "Absolute value, or the magnitude of a complex number: `abs(x)`",
        "acos" => "Arc cosine, in radians: `acos(x)`",
        "asin" => "Arc sine, in radians: `asin(x)`",
        "atan" => "Arc tangent, in radians: `atan(x)`",
        "atan2" => "Angle of the point (x, y), or of a complex number, in radians: `atan2(y, x)`, `atan2(z)`",
        "sin" => "Sine of an angle in radians: `sin(x)`",
        "cos" => "Cosine of an angle in radians: `cos(x)`",
        "tan" => "Tangent of an angle in radians: `tan(x)`",
        "sqrt" => "Square root: `sqrt(x)`",
        "cbrt" => "Cube root: `cbrt(x)`",
        "ln" => "Natural logarithm: `ln(x)`",
        "log" => "Logarithm, base 10 or a given base: `log(x)`, `log(x, 2)`",
        "pow" => "Power. x to the n, squared when n is left out: `pow(x, n)`",
        "hypot" => "Hypotenuse length of a right triangle, or the magnitude of a complex number: `hypot(a, b)`, `hypot(z)`",
        "copysign" => "Magnitude of x with the sign of s: `copysign(x, s)`",
        "fmod" => "Floating-point remainder of x by m: `fmod(x, m)`",
        "to_bits" => "Bit pattern of a float, as a whole number: `f32::to_bits(1.5)` is 1069547520, `f64::to_bits(x)`",
        "from_bits" => "Float with a given bit pattern: `f32::from_bits(1069547520)` is 1.5, `f64::from_bits(n)`",
        "floor" => "Rounds down, optionally at a number of decimal places: `floor(x)`, `floor(x, 2)`",
        "ceil" => "Rounds up, optionally at a number of decimal places: `ceil(x)`, `ceil(x, 2)`",
        "round" => "Rounds to nearest, optionally at a number of decimal places: `round(x)`, `round(x, 2)`",
        "big" => "Exact big integer; needs `enable bignum`: `big(12)`",
        "rational" => "Exact fraction; needs `enable bignum`: `rational(1, 3)`, whose `.n` is 1 and `.m` is 3",
        "real" => "Arbitrary-precision decimal; needs `enable bignum`: `real(\"0.1\")`",
        "complex" => "Complex number from real and imaginary parts; needs `enable bignum`: `complex(1, 2)`",
        "sum" => "Sum of the numbers in an array, nested arrays included: `sum(xs)`",
        "avg" => "Mean of the numbers in an array: `avg(xs)`",
        "min" => "Smallest number in an array: `min(xs)`",
        "max" => "Largest number in an array: `max(xs)`",
        "count" => "Number of numeric elements: `count(xs)`",
        "std_devp" => "Population standard deviation: `std_devp(xs)`",
        "std_devs" => "Sample standard deviation: `std_devs(xs)`",
        "len" => "Number of elements, or characters in a string: `len(xs)`",
        "range" => "Whole numbers from a up to, not including, b: `range(0, 5)`",
        "push" => "Array with v appended; a ring takes v in place: `push(xs, v)`",
        "println" => "A formatted line, shown where it is evaluated. `{}` takes the next argument, `{:?}` shows its debug form: `println!(\"sum: {}\", total)`",
        "format" => "Formatted text. `{}` takes the next argument, `{:?}` shows its debug form: `format!(\"{} + {} = {}\", a, b, a + b)`",
        "panic" => "Fails with a message of your own: `panic!(\"out of range\")`",
        "assert" => "Fails when the condition is false, with the condition or a message: `assert!(n > 0)`",
        "assert_eq" => "Fails when the two values differ, showing both: `assert_eq!(a, b)`",
        "read_to_string" => "A file's text, from a path beside the Cord: `read_to_string(\"notes.txt\")`",
        "lines" => "The lines of a text: `lines(report)`",
        "split" => "The pieces of a text on either side of each separator: `split(\"a,b,c\", \",\")`",
        "contains" => "True when the text holds the part: `contains(report, \"cold:\")`",
        "occurrences" => "How many times the part appears in the text, without overlaps: `occurrences(report, \"cold:\")`",
        "after" => "The text that follows the first appearance of a marker: `after(report, \"== rows\")`",
        "between" => "The text after a start marker, up to the first stop marker or the end: `between(report, \"== rows\", \"\\n== \")`",
        "read" => "A file's bytes as numbers from 0 to 255: `read(\"pluck.wav\")`",
        "map" => "Applies f to each element: `map(xs, |x| x * 2)`",
        "each" => "Calls f on each element, for its effects: `each(xs, f)`",
        "fold" => "Combines elements into one value, starting from a seed: `fold(xs, 0, |acc, x| acc + x)`",
        "reduce" => "Combines elements into one value, starting from the first: `reduce(xs, |a, b| a + b)`",
        "scan" => "Running fold, keeping every intermediate value: `scan(xs, 0, |acc, x| acc + x)`",
        "filter" => "Elements for which f holds: `filter(xs, |x| x > 0)`",
        "find" => "First element for which f holds, or void: `find(xs, |x| x > 0)`",
        "all" => "True when f holds for every element: `all(xs, |x| x > 0)`",
        "any" => "True when f holds for some element: `any(xs, |x| x > 0)`",
        "take_while" => "Leading elements while f holds: `take_while(xs, |x| x > 0)`",
        "skip_while" => "Elements after the leading run where f holds: `skip_while(xs, |x| x > 0)`",
        "inspect" | "tap" => "Calls f on each element and returns the array unchanged: `inspect(xs, f)`",
        "flat_map" => "Maps each element and splices array results: `flat_map(xs, f)`",
        "iter" => "Elements as an array; a ring reads oldest to newest: `iter(r)`",
        "take" => "First n elements: `take(xs, 3)`",
        "skip" | "drop" => "Elements after the first n: `skip(xs, 2)`",
        "chunk" => "Splits an array into pieces of n: `chunk(xs, 3)`",
        "window" => "Overlapping runs of n: `window(xs, 3)`",
        "zip" => "Pairs elements by position: `zip(a, b)`",
        "flatten" => "Flattens one level of nesting: `flatten(xs)`",
        "distinct" | "unique" => "Elements without repeats, first occurrence kept: `distinct(xs)`",
        "delta" => "Differences between neighbours: `delta(xs)`",
        "sort" => "Sorted copy, numeric when every element is a number: `sort(xs)`",
        "sort_by" => "Sorted copy, ordered by the key f gives: `sort_by(xs, |x| x.age)`",
        "rand" => "Random number: `rand()` in [0, 1), `rand(n)` a whole number below n, `rand(lo, hi)`, `rand(xs)` an element",
        "seed" => "Seeds the random generator so `rand` repeats: `seed(42)`",
        "extensions" => "The extensions added to this interpreter, in the order they were added: `extensions()`",
        "module_paths" => "Registered module paths: `module_paths()`",
        "module_subpaths" => "Registered sub-module paths: `module_subpaths()`",
        _ => return None,
    })
}
