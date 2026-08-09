mod cell;
mod expr;
mod stmt;

use std::rc::Rc;

use super::ast::Stmt;
use super::diagnostic::{Diagnostic, Span};
use super::hooks::InterpreterHook;
use super::token::{tokenize, Lexicon, Token, TokenKind};

static EOF_KIND: TokenKind = TokenKind::Eof;

pub struct Parser {
    pub(super) tokens: Vec<Token>,
    pub(super) pos: usize,
    pub(super) hooks: Vec<Rc<dyn InterpreterHook>>,
}

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        Parser { tokens, pos: 0, hooks: Vec::new() }
    }

    pub fn with_hooks(tokens: Vec<Token>, hooks: Vec<Rc<dyn InterpreterHook>>) -> Self {
        Parser { tokens, pos: 0, hooks }
    }

    pub fn peek(&self) -> &TokenKind {
        self.tokens.get(self.pos).map(|t| &t.kind).unwrap_or(&EOF_KIND)
    }

    pub fn advance(&mut self) -> TokenKind {
        let kind = self.tokens.get(self.pos).map(|t| t.kind.clone()).unwrap_or(TokenKind::Eof);
        self.pos += 1;
        kind
    }

    pub(super) fn peek_span(&self) -> Span {
        self.tokens.get(self.pos).map(|t| t.span)
            .or_else(|| self.tokens.last().map(|t| t.span))
            .unwrap_or(Span::zero())
    }

    pub(super) fn prev_span(&self) -> Span {
        self.tokens.get(self.pos.saturating_sub(1)).map(|t| t.span).unwrap_or(Span::zero())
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

    pub fn parse_program(&mut self) -> Result<Vec<Stmt>, Diagnostic> {
        Ok(self.parse_program_spanned()?.into_iter().map(|(s, _)| s).collect())
    }

    pub fn parse_program_spanned(&mut self) -> Result<Vec<(Stmt, Span)>, Diagnostic> {
        let mut stmts = Vec::new();
        self.skip_newlines();
        while self.peek() != &TokenKind::Eof {
            let start = self.peek_span().start;
            let stmt = self.parse_stmt()?;
            let end = self.prev_span().end.max(start);
            stmts.push((stmt, Span::new(start, end)));
            self.skip_newlines();
        }
        Ok(stmts)
    }

    pub fn parse_block(&mut self) -> Result<Vec<Stmt>, Diagnostic> {
        self.expect(&TokenKind::LBrace)?;
        self.skip_newlines();
        let mut stmts = Vec::new();
        while self.peek() != &TokenKind::RBrace && self.peek() != &TokenKind::Eof {
            stmts.push(self.parse_stmt()?);
            self.skip_newlines();
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(stmts)
    }
}

pub fn parse_program(source: &str) -> Result<Vec<Stmt>, Diagnostic> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let lex = Lexicon {
        spice: super::spice::source_enables_spice(trimmed),
        exact: super::value_tower::source_enables_dashu(trimmed),
    };
    let tokens = tokenize(trimmed, lex)?;
    let mut parser = Parser::new(tokens);
    parser.parse_program()
}
