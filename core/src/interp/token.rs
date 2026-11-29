use std::str::FromStr;

use dashu::integer::{IBig, UBig};
use dashu::rational::RBig;

use super::ast::Op;
use super::diagnostic::{Diagnostic, Span};
use super::spice::parse_spice_suffix;
use super::value::{Num, Value};
use super::value_tower::whole_big;

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Number(f64),
    BigInt(IBig),
    Rational(RBig),
    Spice(f64, String),
    Semicolon,
    Pair,
    Str(String),
    Bool(bool),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Eq,
    EqEq,
    BangEq,
    Lt,
    Gt,
    LtEq,
    GtEq,
    And,
    Or,
    Pipe,
    Amp,
    Xor,
    Shl,
    Shr,
    Bang,
    Not,
    Tilde,
    Colon,
    DotDot,
    Dot,
    Arrow,
    At,
    Let,
    Const,
    While,
    Fn,
    If,
    Else,
    For,
    In,
    Return,
    Is,
    Use,
    Impl,
    Trait,
    Struct,
    Enum,
    Pub,
    ColonColon,
    CompoundAssign(Op),
    DocComment(String),
    Newline,
    Eof,
}

impl std::fmt::Display for TokenKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let glyph = match self {
            TokenKind::Number(n) => return write!(f, "`{}`", super::value::format_number(*n)),
            TokenKind::BigInt(n) => return write!(f, "`{n}`"),
            TokenKind::Rational(n) => return write!(f, "`{n}`"),
            TokenKind::Spice(n, unit) => return write!(f, "`{}{unit}`", super::value::format_number(*n)),
            TokenKind::Str(s) => return write!(f, "`{s:?}`"),
            TokenKind::Bool(b) => return write!(f, "`{b}`"),
            TokenKind::Ident(name) => return write!(f, "`{name}`"),
            TokenKind::DocComment(_) => return write!(f, "a doc comment"),
            TokenKind::Newline => return write!(f, "the end of the line"),
            TokenKind::Eof => return write!(f, "the end of the text"),
            TokenKind::Semicolon => ";",
            TokenKind::Pair => ";;",
            TokenKind::Plus => "+",
            TokenKind::Minus => "-",
            TokenKind::Star => "*",
            TokenKind::Slash => "/",
            TokenKind::Percent => "%",
            TokenKind::Caret => "^",
            TokenKind::LParen => "(",
            TokenKind::RParen => ")",
            TokenKind::LBrace => "{",
            TokenKind::RBrace => "}",
            TokenKind::LBracket => "[",
            TokenKind::RBracket => "]",
            TokenKind::Comma => ",",
            TokenKind::Eq => "=",
            TokenKind::EqEq => "==",
            TokenKind::BangEq => "!=",
            TokenKind::Lt => "<",
            TokenKind::Gt => ">",
            TokenKind::LtEq => "<=",
            TokenKind::GtEq => ">=",
            TokenKind::And => "&&",
            TokenKind::Or => "||",
            TokenKind::Pipe => "|",
            TokenKind::Amp => "&",
            TokenKind::Xor => "xor",
            TokenKind::Shl => "<<",
            TokenKind::Shr => ">>",
            TokenKind::Bang => "!",
            TokenKind::Not => "not",
            TokenKind::Tilde => "~",
            TokenKind::Colon => ":",
            TokenKind::DotDot => "..",
            TokenKind::Dot => ".",
            TokenKind::Arrow => "->",
            TokenKind::At => "@",
            TokenKind::Let => "let",
            TokenKind::Const => "const",
            TokenKind::While => "while",
            TokenKind::Fn => "fn",
            TokenKind::If => "if",
            TokenKind::Else => "else",
            TokenKind::For => "for",
            TokenKind::In => "in",
            TokenKind::Return => "return",
            TokenKind::Is => "is",
            TokenKind::Use => "use",
            TokenKind::Impl => "impl",
            TokenKind::Trait => "trait",
            TokenKind::Struct => "struct",
            TokenKind::Enum => "enum",
            TokenKind::Pub => "pub",
            TokenKind::ColonColon => "::",
            TokenKind::CompoundAssign(op) => COMPOUND_ASSIGNMENTS.iter().find(|(_, o)| o == op).map_or("=", |(text, _)| text),
        };
        write!(f, "`{glyph}`")
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Lexicon {
    pub spice: bool,
    pub exact: bool,
}

impl Lexicon {
    pub fn for_source(src: &str) -> Self {
        let on = super::enables::in_source(src);
        Lexicon { spice: on[super::enables::SPICE], exact: on[super::enables::BIGNUM] }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    pub written_as_float: bool,
}

impl Token {
    pub fn new(kind: TokenKind, span: Span) -> Self {
        Token { kind, span, written_as_float: false }
    }

    pub fn synthetic(kind: TokenKind) -> Self {
        Token { kind, span: Span::zero(), written_as_float: false }
    }

    fn number(kind: TokenKind, span: Span, written_as_float: bool) -> Self {
        Token { kind, span, written_as_float }
    }

    pub fn splice(
        toks: &mut Vec<Token>,
        range: std::ops::Range<usize>,
        kinds: impl IntoIterator<Item = TokenKind>,
    ) {
        let span = replaced_span(toks, range.clone());
        let stamped: Vec<Token> = kinds.into_iter().map(|k| Token::new(k, span)).collect();
        toks.splice(range, stamped);
    }
}

fn replaced_span(toks: &[Token], range: std::ops::Range<usize>) -> Span {
    let hi = range.end.min(toks.len());
    let lo = range.start.min(hi);
    let positioned = |t: &Token| t.span.is_positioned().then_some(t.span);
    toks[lo..hi].iter().filter_map(positioned).reduce(Span::union)
        .or_else(|| toks[..lo].iter().rev().find_map(positioned))
        .or_else(|| toks[hi..].iter().find_map(positioned))
        .unwrap_or(Span::zero())
}

fn doc_comment_text(comment: &str) -> Option<String> {
    let rest = comment.strip_prefix("///")?;
    if rest.starts_with('/') {
        return None;
    }
    Some(rest.strip_prefix(' ').unwrap_or(rest).trim_end().to_string())
}

fn block_comment_close(chars: &[char], open: usize, at: Span) -> Result<usize, Diagnostic> {
    let len = chars.len();
    let mut depth = 1usize;
    let mut i = open + 2;
    while i + 1 < len {
        if chars[i] == '/' && chars[i + 1] == '*' {
            depth += 1;
            i += 2;
        } else if chars[i] == '*' && chars[i + 1] == '/' {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return Ok(i);
            }
        } else {
            i += 1;
        }
    }
    Err(Diagnostic::spanned("unclosed `/*` comment: close it with `*/`", at))
}

fn block_doc_close(chars: &[char], body: usize, at: Span) -> Result<usize, Diagnostic> {
    let len = chars.len();
    let mut i = body;
    while i + 2 < len {
        if chars[i] == '*' && chars[i + 1] == '/' && chars[i + 2] == '/' {
            return Ok(i);
        }
        i += 1;
    }
    Err(Diagnostic::spanned("unclosed `//*` doc: close it with `*//`", at))
}

fn block_doc_text(body: &str) -> String {
    let body = body.trim();
    let mut lines = body.lines();
    let mut out: Vec<String> = Vec::new();
    if let Some(first) = lines.next() {
        out.push(first.trim_end().to_string());
    }
    let rest: Vec<&str> = lines.collect();
    let indent = rest
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start().len())
        .min()
        .unwrap_or(0);
    for line in rest {
        let line = line.trim_end();
        out.push(if line.len() > indent { line[indent..].to_string() } else { String::new() });
    }
    out.join("\n")
}

fn try_consume_exponent(chars: &[char], i: &mut usize) -> Option<String> {
    let len = chars.len();
    if *i >= len { return None; }
    if chars[*i] != 'e' && chars[*i] != 'E' { return None; }
    let mut j = *i + 1;
    if j < len && (chars[j] == '+' || chars[j] == '-') { j += 1; }
    if j >= len || !chars[j].is_ascii_digit() { return None; }
    while j < len && chars[j].is_ascii_digit() { j += 1; }
    let exp = chars[*i + 1..j].iter().collect();
    *i = j;
    Some(exp)
}

fn exact_literal(digits: &str, exp: i32) -> Option<TokenKind> {
    let (int_part, frac_part) = digits.split_once('.').unwrap_or((digits, ""));
    let mantissa = IBig::from_str(&format!("{}{}", int_part, frac_part)).ok()?;
    let scale = exp - frac_part.len() as i32;
    if scale >= 0 {
        return Some(TokenKind::BigInt(mantissa * IBig::from(10).pow(scale as usize)));
    }
    let ratio = RBig::from_parts(mantissa, UBig::from(10u8).pow((-scale) as usize));
    Some(match ratio.denominator() == &UBig::ONE {
        true => TokenKind::BigInt(ratio.numerator().clone()),
        false => TokenKind::Rational(ratio),
    })
}

fn finalize_number(
    tokens: &mut Vec<Token>,
    chars: &[char],
    i: &mut usize,
    spice: bool,
    exact: bool,
    num_start: usize,
    byte_offsets: &[usize],
) -> Result<(), Diagnostic> {
    let digits: String = chars[num_start..*i].iter().collect();
    let exp_follows = *i < chars.len() && (chars[*i] == 'e' || chars[*i] == 'E');

    let exponent = try_consume_exponent(chars, i);
    let literal: String = chars[num_start..*i].iter().collect();
    let literal_span = Span::new(byte_offsets[num_start], byte_offsets[*i]);
    let written_as_float = digits.contains('.') || exponent.is_some();
    let out_of_range = || Diagnostic::spanned(format!("number out of range: {literal}"), literal_span);
    let value: f64 = literal.parse().map_err(|_| Diagnostic::spanned(format!("invalid number: {literal}"), literal_span))?;
    let len = chars.len();

    let run_start = *i;
    let mut run_end = run_start;
    while run_end < len && (chars[run_end].is_alphabetic() || chars[run_end] == 'µ' || chars[run_end] == 'μ') {
        run_end += 1;
    }

    if spice && run_end > run_start {
        let run: String = chars[run_start..run_end].iter().collect();
        if let Some((scale, unit)) = parse_spice_suffix(&run) {
            let scaled = value * scale;
            if scaled.is_infinite() {
                return Err(out_of_range());
            }
            tokens.push(Token::new(
                TokenKind::Spice(scaled, unit),
                Span::new(byte_offsets[num_start], byte_offsets[run_end]),
            ));
            *i = run_end;
            return Ok(());
        }
    }
    if !spice && run_end - run_start == 1 {
        let c = chars[run_start];
        if c == 'f' || c == 'F' {
            if value.is_infinite() {
                return Err(out_of_range());
            }
            tokens.push(Token::number(
                TokenKind::Number(value),
                Span::new(byte_offsets[num_start], byte_offsets[run_end]),
                true,
            ));
            *i = run_end;
            return Ok(());
        }
    }
    if exact {
        let exp: i32 = exponent.as_deref().map_or(Ok(0), str::parse).map_err(|_| out_of_range())?;
        if let Some(kind) = exact_literal(&digits, exp) {
            tokens.push(Token::number(kind, literal_span, written_as_float));
            push_implicit_star(tokens, chars, *i, byte_offsets);
            return Ok(());
        }
    }
    if !exp_follows && !digits.contains('.') && value.abs() >= 2f64.powi(53)
        && let Ok(int_value) = IBig::from_str(&digits)
        && let Value::Big(Num::Int(past)) = whole_big(int_value)
    {
        tokens.push(Token::new(TokenKind::BigInt(past), literal_span));
        push_implicit_star(tokens, chars, *i, byte_offsets);
        return Ok(());
    }
    if value.is_infinite() {
        return Err(out_of_range());
    }
    tokens.push(Token::number(TokenKind::Number(value), literal_span, written_as_float));
    push_implicit_star(tokens, chars, *i, byte_offsets);
    Ok(())
}

fn push_implicit_star(tokens: &mut Vec<Token>, chars: &[char], i: usize, byte_offsets: &[usize]) {
    if i < chars.len() {
        let c = chars[i];
        if c.is_alphabetic() || c == '_' || c == '(' || c == 'µ' || c == 'μ' {
            tokens.push(Token::new(TokenKind::Star, Span::new(byte_offsets[i], byte_offsets[i])));
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InlineDoc {
    pub span: Span,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lexed {
    pub tokens: Vec<Token>,
    pub inline_docs: Vec<InlineDoc>,
}

const COMPOUND_ASSIGNMENTS: [(&str, Op); 10] = [
    ("<<=", Op::Shl),
    (">>=", Op::Shr),
    ("+=", Op::Add),
    ("-=", Op::Sub),
    ("*=", Op::Mul),
    ("/=", Op::Div),
    ("%=", Op::Mod),
    ("^=", Op::Pow),
    ("&=", Op::BitAnd),
    ("|=", Op::BitOr),
];

fn compound_assignment(rest: &[char]) -> Option<(usize, Op)> {
    COMPOUND_ASSIGNMENTS.iter().find_map(|(text, op)| {
        let width = text.chars().count();
        let spelled = rest.len() >= width && rest.iter().take(width).copied().eq(text.chars());
        let not_equality = rest.get(width) != Some(&'=');
        (spelled && not_equality).then_some((width, *op))
    })
}

pub fn tokenize(input: &str, lex: Lexicon) -> Result<Vec<Token>, Diagnostic> {
    lex_source(input, lex).map(|l| l.tokens)
}

pub fn lex_source(input: &str, lex: Lexicon) -> Result<Lexed, Diagnostic> {
    let Lexicon { spice, exact } = lex;
    let mut tokens = Vec::new();
    let mut inline_docs: Vec<InlineDoc> = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();

    let byte_offsets: Vec<usize> = {
        let mut v = Vec::with_capacity(len + 1);
        let mut b = 0usize;
        for c in &chars {
            v.push(b);
            b += c.len_utf8();
        }
        v.push(b);
        v
    };
    let span = |a: usize, b: usize| Span::new(byte_offsets[a], byte_offsets[b]);

    let mut i = 0;
    while i < len {
        let start = i;
        let c = chars[i];
        if let Some((width, op)) = compound_assignment(&chars[i..]) {
            tokens.push(Token::new(TokenKind::CompoundAssign(op), span(start, start + width)));
            i += width;
            continue;
        }
        match c {
            ' ' | '\t' | '\r' => { i += 1; }
            '\n' => { tokens.push(Token::new(TokenKind::Newline, span(start, start + 1))); i += 1; }
            '+' => { tokens.push(Token::new(TokenKind::Plus, span(start, start + 1))); i += 1; }
            '-' => {
                if i + 1 < len && chars[i + 1] == '>' {
                    tokens.push(Token::new(TokenKind::Arrow, span(start, start + 2)));
                    i += 2;
                    continue;
                }
                if i + 1 < len && (chars[i + 1].is_ascii_digit() || chars[i + 1] == '.') {
                    let can_be_neg = if tokens.is_empty() {
                        true
                    } else {
                        matches!(tokens.last().map(|t| &t.kind), Some(
                            TokenKind::Plus | TokenKind::Minus | TokenKind::Star | TokenKind::Slash |
                            TokenKind::Percent | TokenKind::Caret | TokenKind::LParen | TokenKind::LBracket |
                            TokenKind::Comma | TokenKind::Eq | TokenKind::EqEq | TokenKind::BangEq |
                            TokenKind::Lt | TokenKind::Gt | TokenKind::LtEq | TokenKind::GtEq |
                            TokenKind::And | TokenKind::Or | TokenKind::Pipe | TokenKind::Bang | TokenKind::Not | TokenKind::Tilde |
                            TokenKind::Amp | TokenKind::Xor | TokenKind::Shl | TokenKind::Shr |
                            TokenKind::Newline | TokenKind::Colon
                        ))
                    };
                    if can_be_neg {
                        i += 1;
                        while i < len && (chars[i].is_ascii_digit() || (chars[i] == '.' && !(i + 1 < len && chars[i + 1] == '.'))) {
                            i += 1;
                        }
                        finalize_number(&mut tokens, &chars, &mut i, spice, exact, start, &byte_offsets)?;
                    } else {
                        tokens.push(Token::new(TokenKind::Minus, span(start, start + 1)));
                        i += 1;
                    }
                } else {
                    tokens.push(Token::new(TokenKind::Minus, span(start, start + 1)));
                    i += 1;
                }
            }
            '*' => { tokens.push(Token::new(TokenKind::Star, span(start, start + 1))); i += 1; }
            '/' => {
                let at_line_start = matches!(tokens.last().map(|t: &Token| &t.kind), None | Some(TokenKind::Newline));
                if at_line_start && i + 2 < len && chars[i + 1] == '/' && chars[i + 2] == '*' {
                    let body = i + 3;
                    let close = block_doc_close(&chars, body, span(start, start + 3))?;
                    let text: String = chars[body..close].iter().collect();
                    tokens.push(Token::new(TokenKind::DocComment(block_doc_text(&text)), span(start, close + 3)));
                    i = close + 3;
                } else if i + 1 < len && chars[i + 1] == '/' {
                    while i < len && chars[i] != '\n' { i += 1; }
                    let text: String = chars[start..i].iter().collect();
                    if at_line_start && let Some(doc) = doc_comment_text(&text) {
                        tokens.push(Token::new(TokenKind::DocComment(doc), span(start, i)));
                    }
                } else if i + 1 < len && chars[i + 1] == '*' {
                    i = block_comment_close(&chars, i, span(start, start + 2))?;
                } else {
                    tokens.push(Token::new(TokenKind::Slash, span(start, start + 1)));
                    i += 1;
                }
            }
            '%' => { tokens.push(Token::new(TokenKind::Percent, span(start, start + 1))); i += 1; }
            '^' => { tokens.push(Token::new(TokenKind::Caret, span(start, start + 1))); i += 1; }
            '(' => { tokens.push(Token::new(TokenKind::LParen, span(start, start + 1))); i += 1; }
            ')' => { tokens.push(Token::new(TokenKind::RParen, span(start, start + 1))); i += 1; }
            '{' => { tokens.push(Token::new(TokenKind::LBrace, span(start, start + 1))); i += 1; }
            '}' => { tokens.push(Token::new(TokenKind::RBrace, span(start, start + 1))); i += 1; }
            '[' => { tokens.push(Token::new(TokenKind::LBracket, span(start, start + 1))); i += 1; }
            ']' => { tokens.push(Token::new(TokenKind::RBracket, span(start, start + 1))); i += 1; }
            ',' => { tokens.push(Token::new(TokenKind::Comma, span(start, start + 1))); i += 1; }
            ';' if i + 1 < len && chars[i + 1] == ';' => {
                tokens.push(Token::new(TokenKind::Pair, span(start, start + 2))); i += 2;
            }
            ';' => { tokens.push(Token::new(TokenKind::Semicolon, span(start, start + 1))); i += 1; }
            ':' => {
                if i + 1 < len && chars[i + 1] == ':' {
                    tokens.push(Token::new(TokenKind::ColonColon, span(start, start + 2))); i += 2;
                } else {
                    tokens.push(Token::new(TokenKind::Colon, span(start, start + 1))); i += 1;
                }
            }
            '.' if i + 1 < len && chars[i + 1] == '.' => {
                tokens.push(Token::new(TokenKind::DotDot, span(start, start + 2))); i += 2;
            }
            '.' if !(i + 1 < len && chars[i + 1].is_ascii_digit()) => {
                tokens.push(Token::new(TokenKind::Dot, span(start, start + 1))); i += 1;
            }
            '!' => {
                if i + 1 < len && chars[i + 1] == '=' {
                    tokens.push(Token::new(TokenKind::BangEq, span(start, start + 2))); i += 2;
                } else {
                    tokens.push(Token::new(TokenKind::Bang, span(start, start + 1))); i += 1;
                }
            }
            '~' => { tokens.push(Token::new(TokenKind::Tilde, span(start, start + 1))); i += 1; }
            '\\' if i + 2 < len && chars[i + 1] == '\\' && chars[i + 2] == '\\' => {
                let body = i + 3;
                let close = (body..len.saturating_sub(2))
                    .find(|&j| chars[j] == '\\' && chars[j + 1] == '\\' && chars[j + 2] == '\\')
                    .ok_or_else(|| Diagnostic::spanned(
                        "unclosed `\\\\\\` doc: close it with `\\\\\\`",
                        span(start, start + 3),
                    ))?;
                let text: String = chars[body..close].iter().collect();
                inline_docs.push(InlineDoc { span: span(start, close + 3), text: text.trim().to_string() });
                i = close + 3;
            }
            '\\' if i + 1 < len && chars[i + 1] == '\\' => {
                let body = i + 2;
                let close = (body..len.saturating_sub(1))
                    .take_while(|&j| chars[j] != '\n')
                    .find(|&j| chars[j] == '\\' && chars[j + 1] == '\\')
                    .ok_or_else(|| Diagnostic::spanned(
                        "unclosed `\\\\` doc: close it with `\\\\` on the same line",
                        span(start, start + 2),
                    ))?;
                let text: String = chars[body..close].iter().collect();
                inline_docs.push(InlineDoc { span: span(start, close + 2), text: text.trim().to_string() });
                i = close + 2;
            }
            '@' => { tokens.push(Token::new(TokenKind::At, span(start, start + 1))); i += 1; }
            '=' => {
                if i + 1 < len && chars[i + 1] == '=' {
                    tokens.push(Token::new(TokenKind::EqEq, span(start, start + 2))); i += 2;
                } else {
                    tokens.push(Token::new(TokenKind::Eq, span(start, start + 1))); i += 1;
                }
            }
            '<' if i + 1 < len && chars[i + 1] == '<' => {
                tokens.push(Token::new(TokenKind::Shl, span(start, start + 2))); i += 2;
            }
            '>' if i + 1 < len && chars[i + 1] == '>' => {
                tokens.push(Token::new(TokenKind::Shr, span(start, start + 2))); i += 2;
            }
            '<' => {
                if i + 1 < len && chars[i + 1] == '=' {
                    tokens.push(Token::new(TokenKind::LtEq, span(start, start + 2))); i += 2;
                } else {
                    tokens.push(Token::new(TokenKind::Lt, span(start, start + 1))); i += 1;
                }
            }
            '>' => {
                if i + 1 < len && chars[i + 1] == '=' {
                    tokens.push(Token::new(TokenKind::GtEq, span(start, start + 2))); i += 2;
                } else {
                    tokens.push(Token::new(TokenKind::Gt, span(start, start + 1))); i += 1;
                }
            }
            '&' => {
                if i + 1 < len && chars[i + 1] == '&' {
                    tokens.push(Token::new(TokenKind::And, span(start, start + 2))); i += 2;
                } else {
                    tokens.push(Token::new(TokenKind::Amp, span(start, start + 1))); i += 1;
                }
            }
            '|' => {
                if i + 1 < len && chars[i + 1] == '|' {
                    tokens.push(Token::new(TokenKind::Or, span(start, start + 2))); i += 2;
                } else {
                    tokens.push(Token::new(TokenKind::Pipe, span(start, start + 1))); i += 1;
                }
            }
            '"' => {
                i += 1;
                let mut s = String::new();
                while i < len && chars[i] != '"' {
                    if chars[i] == '\\' && i + 1 < len {
                        i += 1;
                        match chars[i] {
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            '\\' => s.push('\\'),
                            '"' => s.push('"'),
                            other => { s.push('\\'); s.push(other); }
                        }
                    } else {
                        s.push(chars[i]);
                    }
                    i += 1;
                }
                if i >= len {
                    return Err(Diagnostic::spanned("unterminated string", span(start, len)));
                }
                i += 1;
                tokens.push(Token::new(TokenKind::Str(s), span(start, i)));
            }
            _ if c.is_ascii_digit() || (c == '.' && i + 1 < len && chars[i + 1].is_ascii_digit()) => {
                while i < len && (chars[i].is_ascii_digit() || (chars[i] == '.' && !(i + 1 < len && chars[i + 1] == '.'))) {
                    i += 1;
                }
                finalize_number(&mut tokens, &chars, &mut i, spice, exact, start, &byte_offsets)?;
            }
            _ if c.is_alphabetic() || c == '_' => {
                while i < len && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                let sp = span(start, i);
                let kind = match word.as_str() {
                    "let" => TokenKind::Let,
                    "const" => TokenKind::Const,
                    "while" => TokenKind::While,
                    "fn" => TokenKind::Fn,
                    "if" => TokenKind::If,
                    "else" => TokenKind::Else,
                    "for" => TokenKind::For,
                    "in" => TokenKind::In,
                    "return" => TokenKind::Return,
                    "true" => TokenKind::Bool(true),
                    "false" => TokenKind::Bool(false),
                    "and" => TokenKind::And,
                    "or" => TokenKind::Or,
                    "not" => TokenKind::Not,
                    "xor" => TokenKind::Xor,
                    "is" => TokenKind::Is,
                    "use" => TokenKind::Use,
                    "impl" => TokenKind::Impl,
                    "trait" => TokenKind::Trait,
                    "Struct" | "struct" => TokenKind::Struct,
                    "enum" => TokenKind::Enum,
                    "pub" => TokenKind::Pub,
                    _ => TokenKind::Ident(word),
                };
                tokens.push(Token::new(kind, sp));
            }
            _ => {
                return Err(Diagnostic::spanned(format!("unexpected character: '{}'", c), span(start, start + 1)));
            }
        }
    }
    tokens.push(Token::new(TokenKind::Eof, Span::new(byte_offsets[len], byte_offsets[len])));
    Ok(Lexed { tokens, inline_docs })
}
