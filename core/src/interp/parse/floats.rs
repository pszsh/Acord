use std::collections::{HashMap, HashSet};

use crate::interp::token::{Token, TokenKind};
use crate::interp::types::canonical_type;

#[derive(Clone)]
pub(crate) struct Floats {
    names: HashSet<String>,
    functions: HashMap<String, bool>,
    fields: HashSet<String>,
}

impl Default for Floats {
    fn default() -> Floats {
        Floats {
            names: FLOAT_CONSTANTS.iter().map(|name| name.to_string()).collect(),
            functions: HashMap::new(),
            fields: HashSet::new(),
        }
    }
}

const FLOAT_CONSTANTS: &[&str] = &["pi", "e"];

const FLOAT_ONLY_BUILTINS: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "hypot", "copysign", "fmod", "sqrt", "cbrt", "ln", "log",
    "floor", "ceil", "round", "avg", "std_devp", "std_devs",
];

const BUILTINS_TYPED_BY_THEIR_ARGUMENTS: &[&str] = &["abs", "pow", "min", "max", "sum"];

pub(super) fn is_float_type(name: &str) -> bool {
    canonical_type(name) == "float"
}

impl Floats {
    pub(super) fn declared_in(tokens: &[Token]) -> Floats {
        let mut floats = Floats::default();
        for (at, token) in tokens.iter().enumerate() {
            match (&token.kind, tokens.get(at + 1).map(|t| &t.kind)) {
                (TokenKind::Fn, Some(TokenKind::Ident(name))) => {
                    floats.functions.insert(name.clone(), returns_a_float(tokens, at + 2));
                }
                (TokenKind::Struct, Some(TokenKind::Ident(_))) => floats.fields.extend(float_fields(tokens, at + 2)),
                _ => {}
            }
        }
        floats
    }

    pub(super) fn carried_into(mut self, declared: Floats) -> Floats {
        self.functions.extend(declared.functions);
        self.fields.extend(declared.fields);
        self
    }

    pub(super) fn bind(&mut self, name: &str, float: bool) {
        match float {
            true => self.names.insert(name.to_string()),
            false => self.names.remove(name),
        };
    }

    pub(super) fn shown_in(&self, tokens: &[Token]) -> bool {
        let mut at = 0;
        while at < tokens.len() {
            let token = &tokens[at];
            if token.written_as_float {
                return true;
            }
            let called = matches!(tokens.get(at + 1).map(|t| &t.kind), Some(TokenKind::LParen));
            match &token.kind {
                TokenKind::Ident(name) => {
                    let after_dot = at > 0 && tokens[at - 1].kind == TokenKind::Dot;
                    if called {
                        let closing = past_closing(tokens, at + 1);
                        if self.call_gives_a_float(name, reaches_a_builtin(tokens, at), arguments(tokens, at + 1, closing)) {
                            return true;
                        }
                        at = closing;
                        continue;
                    }
                    let float = match after_dot {
                        true => self.fields.contains(name),
                        false => self.names.contains(name),
                    };
                    if float {
                        return true;
                    }
                }
                TokenKind::LBracket if at > 0 && ends_a_value(&tokens[at - 1].kind) => {
                    at = past_closing(tokens, at);
                    continue;
                }
                _ => {}
            }
            at += 1;
        }
        false
    }

    fn call_gives_a_float(&self, name: &str, reaches_a_builtin: bool, arguments: &[Token]) -> bool {
        match self.functions.get(name) {
            Some(&float) if !reaches_a_builtin => float,
            _ => self.builtin_gives_a_float(name, arguments),
        }
    }

    fn builtin_gives_a_float(&self, name: &str, arguments: &[Token]) -> bool {
        let name = name.to_ascii_lowercase();
        match name.as_str() {
            "rand" => arguments.is_empty(),
            _ if FLOAT_ONLY_BUILTINS.contains(&name.as_str()) => true,
            _ if BUILTINS_TYPED_BY_THEIR_ARGUMENTS.contains(&name.as_str()) => self.shown_in(arguments),
            _ => false,
        }
    }
}

fn reaches_a_builtin(tokens: &[Token], name_at: usize) -> bool {
    name_at >= 2
        && tokens[name_at - 1].kind == TokenKind::ColonColon
        && matches!(&tokens[name_at - 2].kind, TokenKind::Ident(namespace) if namespace == "cord")
}

fn arguments(tokens: &[Token], open: usize, closing: usize) -> &[Token] {
    let end = match tokens.get(closing.wrapping_sub(1)).map(|t| &t.kind) {
        Some(TokenKind::RParen) if closing - 1 > open => closing - 1,
        _ => closing,
    };
    &tokens[(open + 1).min(end)..end]
}

fn returns_a_float(tokens: &[Token], open: usize) -> bool {
    if tokens.get(open).map(|t| &t.kind) != Some(&TokenKind::LParen) {
        return false;
    }
    let after = past_closing(tokens, open);
    match (tokens.get(after).map(|t| &t.kind), tokens.get(after + 1).map(|t| &t.kind)) {
        (Some(TokenKind::Arrow), Some(TokenKind::Ident(ty))) => is_float_type(ty),
        _ => false,
    }
}

fn float_fields(tokens: &[Token], open: usize) -> Vec<String> {
    if tokens.get(open).map(|t| &t.kind) != Some(&TokenKind::LBrace) {
        return Vec::new();
    }
    let body = &tokens[open + 1..past_closing(tokens, open).saturating_sub(1).max(open + 1)];
    body.windows(3)
        .filter_map(|w| match (&w[0].kind, &w[1].kind, &w[2].kind) {
            (TokenKind::Ident(field), TokenKind::Colon, TokenKind::Ident(ty)) if is_float_type(ty) => Some(field.clone()),
            _ => None,
        })
        .collect()
}

fn past_closing(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0usize;
    for (at, token) in tokens.iter().enumerate().skip(open) {
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth -= 1;
                if depth == 0 {
                    return at + 1;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

fn ends_a_value(kind: &TokenKind) -> bool {
    matches!(kind, TokenKind::Ident(_) | TokenKind::RParen | TokenKind::RBracket | TokenKind::Str(_))
}
