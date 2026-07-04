use crate::interp::ast::{CellRefTarget, Expr};
use crate::interp::diagnostic::Diagnostic;
use crate::interp::tables::parse_cell_address;
use crate::interp::token::TokenKind;

use super::Parser;

impl Parser {
    pub(super) fn parse_cell_ref(&mut self) -> Result<Expr, Diagnostic> {
        self.expect(&TokenKind::At)?;
        let first = match self.advance() {
            TokenKind::Ident(name) => name.to_lowercase(),
            t => return self.err_prev(format!("expected identifier after '@', got {:?}", t)),
        };

        let (block, table) = if self.peek() == &TokenKind::ColonColon {
            self.advance();
            let tname = match self.advance() {
                TokenKind::Ident(name) => name.to_lowercase(),
                t => return self.err_prev(format!("expected table name after '::', got {:?}", t)),
            };
            (Some(first), Some(tname))
        } else {
            (None, Some(first))
        };

        let target = if self.peek() == &TokenKind::Colon {
            self.advance();
            let (c1, r1) = self.parse_cell_addr_token()?;
            if self.peek() == &TokenKind::Colon {
                self.advance();
                let (c2, r2) = self.parse_cell_addr_token()?;
                CellRefTarget::Range(c1, r1, c2, r2)
            } else {
                CellRefTarget::Cell(c1, r1)
            }
        } else if self.peek() == &TokenKind::LBracket {
            self.advance();
            let (c1, r1) = self.parse_cell_addr_token()?;
            self.expect(&TokenKind::Colon)?;
            let (c2, r2) = self.parse_cell_addr_token()?;
            self.expect(&TokenKind::RBracket)?;
            CellRefTarget::Range(c1, r1, c2, r2)
        } else {
            CellRefTarget::Whole
        };

        Ok(Expr::CellRef { block, table, target })
    }

    pub(super) fn parse_solve_macro(&mut self) -> Result<Expr, Diagnostic> {
        match self.advance() {
            TokenKind::Ident(n) if n == "solve" => {}
            t => return self.err_prev(format!("expected 'solve', got {:?}", t)),
        }
        self.expect(&TokenKind::Bang)?;
        self.expect(&TokenKind::LParen)?;
        let var = match self.advance() {
            TokenKind::Ident(n) => n,
            t => return self.err_prev(format!("expected target variable after 'solve!(', got {:?}", t)),
        };
        match self.peek().clone() {
            TokenKind::Comma => { self.advance(); }
            TokenKind::Ident(ref n) if n == "from" => { self.advance(); }
            t => return self.err_here(format!("expected ',' or 'from' in solve!(...), got {:?}", t)),
        }
        let source_fn = match self.advance() {
            TokenKind::Ident(n) => n,
            t => return self.err_prev(format!("expected source function name in solve!(...), got {:?}", t)),
        };
        self.expect(&TokenKind::RParen)?;
        Ok(Expr::SolveMacro { var, source_fn })
    }

    fn parse_cell_addr_token(&mut self) -> Result<(u32, u32), Diagnostic> {
        let name = match self.advance() {
            TokenKind::Ident(n) => n,
            t => return self.err_prev(format!("expected cell address, got {:?}", t)),
        };
        parse_cell_address(&name)
            .ok_or_else(|| Diagnostic::spanned(format!("invalid cell address: {}", name), self.prev_span()))
    }
}
