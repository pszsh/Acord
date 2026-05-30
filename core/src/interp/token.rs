use super::spice::parse_spice_suffix;

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    Number(f64),
    Spice(f64, String),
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
    Bang,
    Tilde,
    Colon,
    DotDot,
    Dot,
    Arrow,
    At,
    Let,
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
    ColonColon,
    Newline,
    Eof,
}

/// parses an optional exponent suffix into a multiplier.
fn try_consume_exponent(chars: &[char], i: &mut usize) -> f64 {
    let len = chars.len();
    if *i >= len { return 1.0; }
    if chars[*i] != 'e' && chars[*i] != 'E' { return 1.0; }
    let mut j = *i + 1;
    if j < len && (chars[j] == '+' || chars[j] == '-') { j += 1; }
    if j >= len || !chars[j].is_ascii_digit() { return 1.0; }
    while j < len && chars[j].is_ascii_digit() { j += 1; }
    let exp: i32 = chars[*i + 1..j].iter().collect::<String>()
        .parse().unwrap_or(0);
    *i = j;
    10f64.powi(exp)
}

/// emits a Number or Spice token with implicit-multiplication Star.
fn finalize_number(
    tokens: &mut Vec<Token>,
    mut value: f64,
    chars: &[char],
    i: &mut usize,
    spice: bool,
) {
    value *= try_consume_exponent(chars, i);
    let len = chars.len();

    let run_start = *i;
    let mut run_end = run_start;
    while run_end < len && (chars[run_end].is_alphabetic() || chars[run_end] == 'µ' || chars[run_end] == 'μ') {
        run_end += 1;
    }

    if spice && run_end > run_start {
        let run: String = chars[run_start..run_end].iter().collect();
        if let Some((scale, unit)) = parse_spice_suffix(&run) {
            tokens.push(Token::Spice(value * scale, unit));
            *i = run_end;
            return;
        }
    }
    // bare f/F suffix consumed silently; all numbers already f64.
    if !spice && run_end - run_start == 1 {
        let c = chars[run_start];
        if c == 'f' || c == 'F' {
            tokens.push(Token::Number(value));
            *i = run_end;
            return;
        }
    }
    tokens.push(Token::Number(value));
    if *i < len {
        let c = chars[*i];
        if c.is_alphabetic() || c == '_' || c == '(' || c == 'µ' || c == 'μ' {
            tokens.push(Token::Star);
        }
    }
}

pub(crate) fn tokenize(input: &str, spice: bool) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut i = 0;

    while i < len {
        let c = chars[i];
        match c {
            ' ' | '\t' | '\r' => { i += 1; }
            '\n' => { tokens.push(Token::Newline); i += 1; }
            '+' => { tokens.push(Token::Plus); i += 1; }
            '-' => {
                if i + 1 < len && chars[i + 1] == '>' {
                    tokens.push(Token::Arrow);
                    i += 2;
                    continue;
                }
                if i + 1 < len && (chars[i + 1].is_ascii_digit() || chars[i + 1] == '.') {
                    let can_be_neg = if tokens.is_empty() {
                        true
                    } else {
                        matches!(tokens.last(), Some(
                            Token::Plus | Token::Minus | Token::Star | Token::Slash |
                            Token::Percent | Token::Caret | Token::LParen | Token::LBracket |
                            Token::Comma | Token::Eq | Token::EqEq | Token::BangEq |
                            Token::Lt | Token::Gt | Token::LtEq | Token::GtEq |
                            Token::And | Token::Or | Token::Bang | Token::Tilde |
                            Token::Newline | Token::Colon
                        ))
                    };
                    if can_be_neg {
                        let start = i;
                        i += 1;
                        while i < len && (chars[i].is_ascii_digit() || (chars[i] == '.' && !(i + 1 < len && chars[i + 1] == '.'))) {
                            i += 1;
                        }
                        let s: String = chars[start..i].iter().collect();
                        let n: f64 = s.parse().map_err(|_| format!("invalid number: {}", s))?;
                        finalize_number(&mut tokens, n, &chars, &mut i, spice);
                    } else {
                        tokens.push(Token::Minus);
                        i += 1;
                    }
                } else {
                    tokens.push(Token::Minus);
                    i += 1;
                }
            }
            '*' => { tokens.push(Token::Star); i += 1; }
            '/' => {
                if i + 1 < len && chars[i + 1] == '/' {
                    while i < len && chars[i] != '\n' { i += 1; }
                } else {
                    tokens.push(Token::Slash);
                    i += 1;
                }
            }
            '%' => { tokens.push(Token::Percent); i += 1; }
            '^' => { tokens.push(Token::Caret); i += 1; }
            '(' => { tokens.push(Token::LParen); i += 1; }
            ')' => { tokens.push(Token::RParen); i += 1; }
            '{' => { tokens.push(Token::LBrace); i += 1; }
            '}' => { tokens.push(Token::RBrace); i += 1; }
            '[' => { tokens.push(Token::LBracket); i += 1; }
            ']' => { tokens.push(Token::RBracket); i += 1; }
            ',' => { tokens.push(Token::Comma); i += 1; }
            ':' => {
                if i + 1 < len && chars[i + 1] == ':' {
                    tokens.push(Token::ColonColon); i += 2;
                } else {
                    tokens.push(Token::Colon); i += 1;
                }
            }
            '.' if i + 1 < len && chars[i + 1] == '.' => {
                tokens.push(Token::DotDot); i += 2;
            }
            '.' if !(i + 1 < len && chars[i + 1].is_ascii_digit()) => {
                tokens.push(Token::Dot); i += 1;
            }
            '!' => {
                if i + 1 < len && chars[i + 1] == '=' {
                    tokens.push(Token::BangEq); i += 2;
                } else {
                    tokens.push(Token::Bang); i += 1;
                }
            }
            '~' => { tokens.push(Token::Tilde); i += 1; }
            '@' => { tokens.push(Token::At); i += 1; }
            '=' => {
                if i + 1 < len && chars[i + 1] == '=' {
                    tokens.push(Token::EqEq); i += 2;
                } else {
                    tokens.push(Token::Eq); i += 1;
                }
            }
            '<' => {
                if i + 1 < len && chars[i + 1] == '=' {
                    tokens.push(Token::LtEq); i += 2;
                } else {
                    tokens.push(Token::Lt); i += 1;
                }
            }
            '>' => {
                if i + 1 < len && chars[i + 1] == '=' {
                    tokens.push(Token::GtEq); i += 2;
                } else {
                    tokens.push(Token::Gt); i += 1;
                }
            }
            '&' => {
                if i + 1 < len && chars[i + 1] == '&' {
                    tokens.push(Token::And); i += 2;
                } else {
                    return Err("unexpected '&', did you mean '&&'?".into());
                }
            }
            '|' => {
                if i + 1 < len && chars[i + 1] == '|' {
                    tokens.push(Token::Or); i += 2;
                } else {
                    return Err("unexpected '|', did you mean '||'?".into());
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
                    return Err("unterminated string".into());
                }
                i += 1;
                tokens.push(Token::Str(s));
            }
            _ if c.is_ascii_digit() || (c == '.' && i + 1 < len && chars[i + 1].is_ascii_digit()) => {
                let start = i;
                while i < len && (chars[i].is_ascii_digit() || (chars[i] == '.' && !(i + 1 < len && chars[i + 1] == '.'))) {
                    i += 1;
                }
                let s: String = chars[start..i].iter().collect();
                let n: f64 = s.parse().map_err(|_| format!("invalid number: {}", s))?;
                finalize_number(&mut tokens, n, &chars, &mut i, spice);
            }
            _ if c.is_alphabetic() || c == '_' => {
                let start = i;
                while i < len && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                match word.as_str() {
                    "let" => tokens.push(Token::Let),
                    "while" => tokens.push(Token::While),
                    "fn" => tokens.push(Token::Fn),
                    "if" => tokens.push(Token::If),
                    "else" => tokens.push(Token::Else),
                    "for" => tokens.push(Token::For),
                    "in" => tokens.push(Token::In),
                    "return" => tokens.push(Token::Return),
                    "true" => tokens.push(Token::Bool(true)),
                    "false" => tokens.push(Token::Bool(false)),
                    "and" => tokens.push(Token::And),
                    "or" => tokens.push(Token::Or),
                    "not" => tokens.push(Token::Bang),
                    "is" => tokens.push(Token::Is),
                    "use" => tokens.push(Token::Use),
                    "impl" => tokens.push(Token::Impl),
                    "trait" => tokens.push(Token::Trait),
                    _ => tokens.push(Token::Ident(word)),
                }
            }
            _ => {
                return Err(format!("unexpected character: '{}'", c));
            }
        }
    }
    tokens.push(Token::Eof);
    Ok(tokens)
}

