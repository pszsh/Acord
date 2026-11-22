mod cell;
mod consts;
mod expr;
mod stmt;

use std::collections::HashSet;
use std::rc::Rc;

use super::ast::{Expr, Op, Stmt};
use super::diagnostic::{Diagnostic, Span};
use super::hooks::InterpreterHook;
use super::token::{lex_source, InlineDoc, Lexicon, Token, TokenKind};

static EOF_KIND: TokenKind = TokenKind::Eof;

pub struct Parser {
    pub(super) tokens: Vec<Token>,
    pub(super) pos: usize,
    pub(super) group_depth: usize,
    pub(super) rust_line: bool,
    pub(super) hooks: Vec<Rc<dyn InterpreterHook>>,
    pub(super) inline_docs: Vec<InlineDoc>,
    pub(super) body_docs: Vec<BodyDocs>,
    consts: HashSet<String>,
}

#[derive(Default)]
pub(super) struct BodyDocs {
    pub(super) locals: Vec<(String, String)>,
    pub(super) returns: Option<String>,
}

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        Parser::with_hooks(tokens, Vec::new())
    }

    pub fn with_hooks(tokens: Vec<Token>, hooks: Vec<Rc<dyn InterpreterHook>>) -> Self {
        Parser {
            tokens,
            pos: 0,
            group_depth: 0,
            rust_line: false,
            hooks,
            inline_docs: Vec::new(),
            body_docs: Vec::new(),
            consts: HashSet::new(),
        }
    }

    pub fn with_inline_docs(mut self, docs: Vec<InlineDoc>) -> Self {
        self.inline_docs = docs;
        self
    }

    pub fn with_consts(mut self, consts: HashSet<String>) -> Self {
        self.consts = consts;
        self
    }

    pub(super) fn inline_doc_after_last(&self) -> Option<String> {
        let last = self.tokens.get(self.pos.checked_sub(1)?)?;
        if !last.span.is_positioned() {
            return None;
        }
        let next_start = self.tokens.get(self.pos).map_or(usize::MAX, |t| t.span.start);
        self.inline_docs
            .iter()
            .find(|d| d.span.start >= last.span.end && d.span.end <= next_start)
            .map(|d| d.text.clone())
    }

    pub(super) fn note_member(&self, name: &str, members: &mut Vec<(String, String)>) {
        if let Some(text) = self.inline_doc_after_last() {
            members.push((name.to_string(), text));
        }
    }

    pub(super) fn note_local(&mut self, name: &str) {
        if let Some(text) = self.inline_doc_after_last()
            && let Some(frame) = self.body_docs.last_mut()
        {
            frame.locals.push((name.to_string(), text));
        }
    }

    pub(super) fn note_return(&mut self) {
        if let Some(text) = self.inline_doc_after_last()
            && let Some(frame) = self.body_docs.last_mut()
        {
            frame.returns = Some(text);
        }
    }

    pub(super) fn doc_before_closing_brace(&self) -> Option<String> {
        let close_at = self.pos.checked_sub(1)?;
        let close = self.tokens.get(close_at)?;
        let before = self.tokens[..close_at].iter().rev().find(|t| t.kind != TokenKind::Newline)?;
        if !before.span.is_positioned() || !close.span.is_positioned() {
            return None;
        }
        self.inline_docs
            .iter()
            .find(|d| d.span.start >= before.span.end && d.span.end <= close.span.start)
            .map(|d| d.text.clone())
    }

    pub(super) fn cursor(&self) -> usize {
        let mut at = self.pos;
        if self.group_depth > 0 {
            while matches!(self.tokens.get(at).map(|t| &t.kind), Some(TokenKind::Newline | TokenKind::DocComment(_))) {
                at += 1;
            }
        }
        at
    }

    pub(super) fn enter_group(&mut self) {
        self.group_depth += 1;
    }

    pub(super) fn leave_group(&mut self) {
        self.group_depth -= 1;
    }

    pub fn peek(&self) -> &TokenKind {
        self.tokens.get(self.cursor()).map(|t| &t.kind).unwrap_or(&EOF_KIND)
    }

    pub fn advance(&mut self) -> TokenKind {
        self.pos = self.cursor();
        let kind = self.tokens.get(self.pos).map(|t| t.kind.clone()).unwrap_or(TokenKind::Eof);
        self.pos += 1;
        kind
    }

    pub(super) fn peek_span(&self) -> Span {
        self.tokens.get(self.cursor()).map(|t| t.span)
            .or_else(|| self.tokens.last().map(|t| t.span))
            .unwrap_or(Span::zero())
    }

    pub(super) fn prev_span(&self) -> Span {
        self.tokens.get(self.pos.saturating_sub(1)).map(|t| t.span).unwrap_or(Span::zero())
    }

    pub(super) fn source_span(&self, from: usize, to: usize) -> Span {
        let hi = to.min(self.tokens.len());
        let lo = from.min(hi);
        self.tokens[lo..hi]
            .iter()
            .filter(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Semicolon))
            .map(|t| t.span)
            .filter(|s| s.is_positioned())
            .reduce(Span::union)
            .unwrap_or(Span::zero())
    }

    pub(super) fn err_here<T>(&self, msg: impl Into<String>) -> Result<T, Diagnostic> {
        Err(Diagnostic::spanned(msg, self.peek_span()))
    }

    pub(super) fn err_prev<T>(&self, msg: impl Into<String>) -> Result<T, Diagnostic> {
        Err(Diagnostic::spanned(msg, self.prev_span()))
    }

    pub fn expect(&mut self, expected: &TokenKind) -> Result<(), Diagnostic> {
        let span = self.peek_span();
        let tok = self.advance();
        if &tok == expected {
            Ok(())
        } else {
            Err(Diagnostic::spanned(format!("expected {:?}, got {:?}", expected, tok), span))
        }
    }

    pub(super) fn parse_type_name(&mut self) -> Result<String, Diagnostic> {
        match self.advance() {
            TokenKind::Ident(t) => Ok(t),
            TokenKind::Struct => Ok("struct".to_string()),
            TokenKind::Slash => Ok("/".to_string()),
            TokenKind::Minus if self.peek() == &TokenKind::Slash => {
                self.advance();
                Ok("-/".to_string())
            }
            t => self.err_prev(format!("expected type name, got {:?}", t)),
        }
    }

    pub fn skip_newlines(&mut self) {
        while self.peek() == &TokenKind::Newline {
            self.advance();
        }
    }

    pub(super) fn kind_past_newlines(&self) -> &TokenKind {
        let mut at = self.cursor();
        while matches!(self.tokens.get(at).map(|t| &t.kind), Some(TokenKind::Newline)) {
            at += 1;
        }
        self.tokens.get(at).map(|t| &t.kind).unwrap_or(&EOF_KIND)
    }

    pub(super) fn end_stmt(&mut self) {
        loop {
            self.skip_newlines();
            if self.peek() == &TokenKind::Semicolon {
                self.advance();
            } else if self.doc_documents_nothing() {
                self.take_doc();
            } else {
                break;
            }
        }
    }

    pub(super) fn take_doc(&mut self) -> Option<String> {
        let mut lines: Vec<String> = Vec::new();
        loop {
            match self.peek() {
                TokenKind::DocComment(text) => {
                    lines.push(text.clone());
                    self.advance();
                }
                TokenKind::Newline if !lines.is_empty() => {
                    self.advance();
                }
                _ => break,
            }
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    fn doc_documents_nothing(&self) -> bool {
        let mut at = self.cursor();
        let mut saw_doc = false;
        loop {
            match self.tokens.get(at).map(|t| &t.kind) {
                Some(TokenKind::DocComment(_)) => saw_doc = true,
                Some(TokenKind::Newline) => {}
                Some(TokenKind::RBrace | TokenKind::Eof) | None => return saw_doc,
                Some(_) => return false,
            }
            at += 1;
        }
    }

    pub fn parse_program(&mut self) -> Result<Vec<Stmt>, Diagnostic> {
        Ok(self.parse_program_spanned()?.into_iter().map(|(s, _)| s).collect())
    }

    pub fn parse_program_spanned(&mut self) -> Result<Vec<(Stmt, Span)>, Diagnostic> {
        let mut stmts = Vec::new();
        self.end_stmt();
        while self.peek() != &TokenKind::Eof {
            let from = self.pos;
            let stmt = self.parse_stmt_in_its_mode()?;
            stmts.push((stmt, self.source_span(from, self.pos)));
            self.end_stmt();
        }
        let mut scopes = consts::Scopes::starting_with(&self.consts);
        for (stmt, span) in &stmts {
            if let Some(refused) = scopes.refused(stmt) {
                return Err(Diagnostic::spanned(refused, *span));
            }
        }
        Ok(stmts)
    }

    fn parse_stmt_in_its_mode(&mut self) -> Result<Stmt, Diagnostic> {
        let rust = self.ends_in_semicolon();
        let outer = std::mem::replace(&mut self.rust_line, rust);
        let stmt = self.parse_stmt();
        self.rust_line = outer;
        stmt
    }

    fn ends_in_semicolon(&self) -> bool {
        let mut depth = 0usize;
        let mut previous: Option<&TokenKind> = None;
        for (at, token) in self.tokens.iter().enumerate().skip(self.pos) {
            match &token.kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace if depth == 0 => return false,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth -= 1,
                TokenKind::Semicolon if depth == 0 => return true,
                TokenKind::Newline if depth == 0 && !previous.is_some_and(owes_an_operand) && !self.dot_after(at) => return false,
                TokenKind::Eof => return false,
                _ => {}
            }
            if token.kind != TokenKind::Newline {
                previous = Some(&token.kind);
            }
        }
        false
    }

    fn dot_after(&self, at: usize) -> bool {
        self.tokens[at..].iter().find(|t| t.kind != TokenKind::Newline).is_some_and(|t| t.kind == TokenKind::Dot)
    }

    pub fn parse_block(&mut self) -> Result<Vec<Stmt>, Diagnostic> {
        self.expect(&TokenKind::LBrace)?;
        let outer = std::mem::take(&mut self.group_depth);
        let body = self.parse_block_body();
        self.group_depth = outer;
        body
    }

    fn parse_block_body(&mut self) -> Result<Vec<Stmt>, Diagnostic> {
        self.end_stmt();
        let mut stmts = Vec::new();
        while self.peek() != &TokenKind::RBrace && self.peek() != &TokenKind::Eof {
            stmts.push(self.parse_stmt_in_its_mode()?);
            self.end_stmt();
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(stmts)
    }
}

fn owes_an_operand(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Plus | TokenKind::Minus | TokenKind::Star | TokenKind::Slash | TokenKind::Percent | TokenKind::Caret
            | TokenKind::Eq | TokenKind::EqEq | TokenKind::BangEq | TokenKind::Lt | TokenKind::Gt | TokenKind::LtEq
            | TokenKind::GtEq | TokenKind::And | TokenKind::Or | TokenKind::Pipe | TokenKind::Amp | TokenKind::Xor
            | TokenKind::Shl | TokenKind::Shr | TokenKind::Bang | TokenKind::Not | TokenKind::Tilde | TokenKind::DotDot
            | TokenKind::Pair | TokenKind::Arrow | TokenKind::Comma | TokenKind::Colon | TokenKind::Dot
    )
}

pub fn parse_program(source: &str) -> Result<Vec<Stmt>, Diagnostic> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let lexed = lex_source(trimmed, Lexicon::for_source(trimmed))?;
    let mut parser = Parser::new(lexed.tokens).with_inline_docs(lexed.inline_docs);
    parser.parse_program()
}

fn negation_in_first_statement(source: &str) -> Result<Op, String> {
    match parse_program(source).map_err(|d| d.message)?.first() {
        Some(Stmt::Let(_, _, Expr::UnaryOp(op, _))) => Ok(*op),
        Some(Stmt::Let(_, _, Expr::BinOp(_, _, right))) => match &**right {
            Expr::UnaryOp(op, _) => Ok(*op),
            other => Err(format!("{source}: the right side is {other:?}, not a negation")),
        },
        other => Err(format!("{source}: begins with {other:?}, not a let")),
    }
}

#[sapling::seed(ends_in_semicolon)]
fn a_bang_on_a_line_ending_in_a_semicolon_is_rusts() -> Result<(), String> {
    crate::interp::is(negation_in_first_statement("let m = !x;"), Ok(Op::BitNot), "let m = !x;")
}

#[sapling::breaks(a_bang_on_a_line_ending_in_a_semicolon_is_rusts)]
fn a_bang_on_a_line_without_one_is_cordials() -> Result<(), String> {
    crate::interp::is(negation_in_first_statement("let m = !x"), Ok(Op::BitNot), "let m = !x")
}

#[sapling::seed(a_bang_on_a_line_ending_in_a_semicolon_is_rusts)]
fn a_statement_continued_past_an_operator_is_one_rust_line() -> Result<(), String> {
    crate::interp::is(negation_in_first_statement("let m = 1 +\n    !x;"), Ok(Op::BitNot), "let m = 1 +, then !x; on the next line")
}

#[sapling::breaks(a_statement_continued_past_an_operator_is_one_rust_line)]
fn a_statement_ended_by_its_newline_is_not_the_next_lines() -> Result<(), String> {
    crate::interp::is(negation_in_first_statement("let m = 1 + !x\nlet n = 2;"), Ok(Op::BitNot), "let m = 1 + !x, then let n = 2;")
}

#[sapling::seed(a_bang_on_a_line_ending_in_a_semicolon_is_rusts)]
fn the_word_not_stays_cordials_on_a_rust_line() -> Result<(), String> {
    crate::interp::is(negation_in_first_statement("let m = not x;"), Ok(Op::Not), "let m = not x;")
}

#[sapling::breaks(the_word_not_stays_cordials_on_a_rust_line)]
fn the_bang_beside_it_is_rusts() -> Result<(), String> {
    crate::interp::is(negation_in_first_statement("let m = !x;"), Ok(Op::Not), "let m = !x;")
}
