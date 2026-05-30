use crate::interp::ast::{CellRefTarget, Expr};
use crate::interp::tables::parse_cell_address;
use crate::interp::token::Token;

use super::Parser;

impl Parser {
    pub(super) fn parse_cell_ref(&mut self) -> Result<Expr, String> {
        self.expect(&Token::At)?;
        let first = match self.advance() {
            Token::Ident(name) => name.to_lowercase(),
            t => return Err(format!("expected identifier after '@', got {:?}", t)),
        };

        let (block, table) = if self.peek() == &Token::ColonColon {
            self.advance();
            let tname = match self.advance() {
                Token::Ident(name) => name.to_lowercase(),
                t => return Err(format!("expected table name after '::', got {:?}", t)),
            };
            (Some(first), Some(tname))
        } else {
            (None, Some(first))
        };

        let target = if self.peek() == &Token::Colon {
            self.advance();
            let (c1, r1) = self.parse_cell_addr_token()?;
            if self.peek() == &Token::Colon {
                self.advance();
                let (c2, r2) = self.parse_cell_addr_token()?;
                CellRefTarget::Range(c1, r1, c2, r2)
            } else {
                CellRefTarget::Cell(c1, r1)
            }
        } else if self.peek() == &Token::LBracket {
            self.advance();
            let (c1, r1) = self.parse_cell_addr_token()?;
            self.expect(&Token::Colon)?;
            let (c2, r2) = self.parse_cell_addr_token()?;
            self.expect(&Token::RBracket)?;
            CellRefTarget::Range(c1, r1, c2, r2)
        } else {
            CellRefTarget::Whole
        };

        Ok(Expr::CellRef { block, table, target })
    }

    pub(super) fn parse_solve_macro(&mut self) -> Result<Expr, String> {
        match self.advance() {
            Token::Ident(n) if n == "solve" => {}
            t => return Err(format!("expected 'solve', got {:?}", t)),
        }
        self.expect(&Token::Bang)?;
        self.expect(&Token::LParen)?;
        let var = match self.advance() {
            Token::Ident(n) => n,
            t => return Err(format!("expected target variable after 'solve!(', got {:?}", t)),
        };
        match self.peek().clone() {
            Token::Comma => { self.advance(); }
            Token::Ident(ref n) if n == "from" => { self.advance(); }
            t => return Err(format!("expected ',' or 'from' in solve!(...), got {:?}", t)),
        }
        let source_fn = match self.advance() {
            Token::Ident(n) => n,
            t => return Err(format!("expected source function name in solve!(...), got {:?}", t)),
        };
        self.expect(&Token::RParen)?;
        Ok(Expr::SolveMacro { var, source_fn })
    }

    fn parse_cell_addr_token(&mut self) -> Result<(u32, u32), String> {
        let name = match self.advance() {
            Token::Ident(n) => n,
            t => return Err(format!("expected cell address, got {:?}", t)),
        };
        parse_cell_address(&name).ok_or_else(|| format!("invalid cell address: {}", name))
    }
}
