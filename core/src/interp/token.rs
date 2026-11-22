use std::str::FromStr;

use dashu::integer::{IBig, UBig};
use dashu::rational::RBig;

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
    Pub,
    ColonColon,
    DocComment(String),
    Newline,
    Eof,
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
}

impl Token {
    pub fn new(kind: TokenKind, span: Span) -> Self {
        Token { kind, span }
    }

    pub fn synthetic(kind: TokenKind) -> Self {
        Token { kind, span: Span::zero() }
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
            tokens.push(Token::new(
                TokenKind::Number(value),
                Span::new(byte_offsets[num_start], byte_offsets[run_end]),
            ));
            *i = run_end;
            return Ok(());
        }
    }
    if exact {
        let exp: i32 = exponent.as_deref().map_or(Ok(0), str::parse).map_err(|_| out_of_range())?;
        if let Some(kind) = exact_literal(&digits, exp) {
            tokens.push(Token::new(kind, literal_span));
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
    tokens.push(Token::new(TokenKind::Number(value), literal_span));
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
                if i + 1 < len && chars[i + 1] == '/' {
                    while i < len && chars[i] != '\n' { i += 1; }
                    let at_line_start = matches!(tokens.last().map(|t: &Token| &t.kind), None | Some(TokenKind::Newline));
                    let text: String = chars[start..i].iter().collect();
                    if at_line_start && let Some(doc) = doc_comment_text(&text) {
                        tokens.push(Token::new(TokenKind::DocComment(doc), span(start, i)));
                    }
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
