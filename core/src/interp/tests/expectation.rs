use crate::interp::value::{type_name, Value};
use crate::interp::Interpreter;

pub(crate) fn session() -> Session {
    Session { interp: Interpreter::new(), broken: None }
}

pub(crate) struct Session {
    interp: Interpreter,
    broken: Option<String>,
}

impl Session {
    pub(crate) fn given(mut self, src: &str) -> Self {
        if self.broken.is_none()
            && let Err(e) = self.interp.exec(src)
        {
            self.broken = Some(format!("setup `{}` did not run: {}", src, e));
        }
        self
    }

    pub(crate) fn eval(mut self, src: &str) -> Outcome {
        match self.broken.take() {
            Some(broken) => Outcome { src: src.to_string(), got: Err(broken) },
            None => Outcome {
                src: src.to_string(),
                got: self.interp.eval(src).map_err(|e| e.to_string()),
            },
        }
    }
}

pub(crate) fn source(src: &str) -> Source {
    Source { src: src.to_string() }
}

pub(crate) struct Source {
    src: String,
}

impl Source {
    fn printed(&self) -> Result<String, String> {
        let stmts = crate::interp::parse_program(&self.src).map_err(|e| e.to_string())?;
        let [stmt] = &stmts[..] else {
            return Err(format!("`{}` is not one statement", self.src));
        };
        crate::interp::unparse::stmt(stmt, 0)
    }

    pub(crate) fn unparses_to(self, wanted: &str) -> Result<(), String> {
        match self.printed() {
            Ok(got) if got == wanted => Ok(()),
            Ok(got) => Err(format!("`{}` printed as {} — wanted {}", self.src, got, wanted)),
            Err(e) => Err(format!("`{}` did not parse: {} — wanted {}", self.src, e, wanted)),
        }
    }

    pub(crate) fn fails_to_parse(self, wanted: &str) -> Result<(), String> {
        match self.printed() {
            Err(e) if e == wanted => Ok(()),
            Err(e) => Err(format!(
                "`{}` failed with {} — wanted it to fail with {}",
                self.src, e, wanted
            )),
            Ok(got) => Err(format!(
                "`{}` printed as {} — wanted it to fail with {}",
                self.src, got, wanted
            )),
        }
    }
}

pub(crate) struct Outcome {
    src: String,
    got: Result<Value, String>,
}

impl Outcome {
    pub(crate) fn is(self, wanted: &str) -> Result<(), String> {
        match &self.got {
            Ok(v) if shown(v) == wanted => Ok(()),
            Ok(v) => Err(format!("`{}` gave {} — wanted {}", self.src, shown(v), wanted)),
            Err(e) => Err(format!("`{}` failed with {} — wanted {}", self.src, e, wanted)),
        }
    }

    pub(crate) fn fails(self, wanted: &str) -> Result<(), String> {
        match &self.got {
            Err(e) if e == wanted => Ok(()),
            Err(e) => Err(format!(
                "`{}` failed with {} — wanted it to fail with {}",
                self.src, e, wanted
            )),
            Ok(v) => Err(format!(
                "`{}` gave {} — wanted it to fail with {}",
                self.src,
                shown(v),
                wanted
            )),
        }
    }
}

fn shown(v: &Value) -> String {
    let rendered = v.display();
    if rendered.is_empty() {
        format!("<{}>", type_name(v))
    } else {
        rendered
    }
}
