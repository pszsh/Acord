mod cell;
mod expr;
mod stmt;

use std::rc::Rc;

use super::ast::Stmt;
use super::hooks::InterpreterHook;
use super::token::{tokenize, Token};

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

    pub fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&Token::Eof)
    }

    pub fn advance(&mut self) -> Token {
        let tok = self.tokens.get(self.pos).cloned().unwrap_or(Token::Eof);
        self.pos += 1;
        tok
    }

    pub fn expect(&mut self, expected: &Token) -> Result<(), String> {
        let tok = self.advance();
        if &tok == expected {
            Ok(())
        } else {
            Err(format!("expected {:?}, got {:?}", expected, tok))
        }
    }

    pub fn skip_newlines(&mut self) {
        while self.peek() == &Token::Newline {
            self.advance();
        }
    }

    pub fn parse_program(&mut self) -> Result<Vec<Stmt>, String> {
        let mut stmts = Vec::new();
        self.skip_newlines();
        while self.peek() != &Token::Eof {
            stmts.push(self.parse_stmt()?);
            self.skip_newlines();
        }
        Ok(stmts)
    }

    pub fn parse_block(&mut self) -> Result<Vec<Stmt>, String> {
        self.expect(&Token::LBrace)?;
        self.skip_newlines();
        let mut stmts = Vec::new();
        while self.peek() != &Token::RBrace && self.peek() != &Token::Eof {
            stmts.push(self.parse_stmt()?);
            self.skip_newlines();
        }
        self.expect(&Token::RBrace)?;
        Ok(stmts)
    }
}

/// parses a cordial source string into a statement list with no hook context.
pub fn parse_program(source: &str) -> Result<Vec<Stmt>, String> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let spice = super::spice::source_enables_spice(trimmed);
    let tokens = tokenize(trimmed, spice)?;
    let mut parser = Parser::new(tokens);
    parser.parse_program()
}
