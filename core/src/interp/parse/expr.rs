use std::rc::Rc;

use crate::interp::ast::{CellRefTarget, Expr, LambdaDef, Op, Stmt};
use crate::interp::diagnostic::Diagnostic;
use crate::interp::tables::parse_cell_address;
use crate::interp::token::TokenKind;

use super::Parser;

impl Parser {
    pub fn parse_expr(&mut self) -> Result<Expr, Diagnostic> {
        let left = self.parse_or()?;
        if self.peek() == &TokenKind::Pipe {
            return self.err_here("unexpected '|', did you mean '||'?");
        }
        if self.peek() == &TokenKind::DotDot {
            self.advance();
            let right = self.parse_or()?;
            return Ok(Expr::Range(Box::new(left), Box::new(right)));
        }
        if self.peek() == &TokenKind::Colon
            && let Expr::Ident(ref start_name) = left
            && let Some((c0, r0)) = parse_cell_address(start_name)
        {
            let saved = self.pos;
            self.advance();
            if let TokenKind::Ident(end_name) = self.peek().clone()
                && let Some((c1, r1)) = parse_cell_address(&end_name)
            {
                self.advance();
                return Ok(Expr::CellRef {
                    block: None,
                    table: None,
                    target: CellRefTarget::Range(c0, r0, c1, r1),
                });
            }
            self.pos = saved;
        }
        Ok(left)
    }

    fn parse_or(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_and()?;
        while self.peek() == &TokenKind::Or {
            self.advance();
            let right = self.parse_and()?;
            left = Expr::BinOp(Op::Or, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_comparison()?;
        while self.peek() == &TokenKind::And {
            self.advance();
            let right = self.parse_comparison()?;
            left = Expr::BinOp(Op::And, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_pair(&mut self) -> Result<Expr, Diagnostic> {
        let left = self.parse_additive()?;
        if self.peek() == &TokenKind::Semicolon {
            self.advance();
            let right = self.parse_additive()?;
            return Ok(Expr::ComplexPair(Box::new(left), Box::new(right)));
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_pair()?;
        loop {
            if self.peek() == &TokenKind::Is {
                self.advance();
                let type_name = match self.advance() {
                    TokenKind::Ident(t) => t,
                    t => {
                        return self.err_prev(format!("expected type name after 'is', got {:?}", t));
                    }
                };
                left = Expr::IsCheck(Box::new(left), type_name);
                continue;
            }
            let op = match self.peek() {
                TokenKind::EqEq => Op::Eq,
                TokenKind::BangEq => Op::Neq,
                TokenKind::Lt => Op::Lt,
                TokenKind::Gt => Op::Gt,
                TokenKind::LtEq => Op::Lte,
                TokenKind::GtEq => Op::Gte,
                _ => break,
            };
            self.advance();
            let right = self.parse_pair()?;
            left = Expr::BinOp(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_additive(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_multiplicative()?;
        loop {
            let op = match self.peek() {
                TokenKind::Plus => Op::Add,
                TokenKind::Minus => Op::Sub,
                _ => break,
            };
            self.advance();
            let right = self.parse_multiplicative()?;
            left = Expr::BinOp(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_power()?;
        loop {
            let op = match self.peek() {
                TokenKind::Star => Op::Mul,
                TokenKind::Slash => Op::Div,
                TokenKind::Percent => Op::Mod,
                _ => break,
            };
            self.advance();
            let right = self.parse_power()?;
            left = Expr::BinOp(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_power(&mut self) -> Result<Expr, Diagnostic> {
        let base = self.parse_unary()?;
        if self.peek() == &TokenKind::Caret {
            self.advance();
            let exp = self.parse_power()?;
            Ok(Expr::BinOp(Op::Pow, Box::new(base), Box::new(exp)))
        } else {
            Ok(base)
        }
    }

    fn parse_unary(&mut self) -> Result<Expr, Diagnostic> {
        match self.peek() {
            TokenKind::Pipe => self.parse_lambda(),
            TokenKind::Or => self.parse_lambda(),
            TokenKind::Bang => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::UnaryOp(Op::Not, Box::new(expr)))
            }
            TokenKind::Minus => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::UnaryOp(Op::Neg, Box::new(expr)))
            }
            TokenKind::Tilde => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::UnaryOp(Op::Strip, Box::new(expr)))
            }
            _ => self.parse_call(),
        }
    }

    fn parse_lambda(&mut self) -> Result<Expr, Diagnostic> {
        let mut params = Vec::new();
        if self.peek() == &TokenKind::Or {
            self.advance();
        } else {
            self.expect(&TokenKind::Pipe)?;
            loop {
                match self.advance() {
                    TokenKind::Ident(p) => params.push(p),
                    t => return self.err_prev(format!("expected closure parameter name, got {:?}", t)),
                }
                match self.peek() {
                    TokenKind::Comma => { self.advance(); }
                    TokenKind::Pipe => { self.advance(); break; }
                    t => return self.err_prev(format!("expected ',' or '|' in closure parameters, got {:?}", t)),
                }
            }
        }
        let body = if self.peek() == &TokenKind::LBrace {
            self.parse_block()?
        } else {
            vec![Stmt::Return(self.parse_expr()?)]
        };
        Ok(Expr::Lambda(Rc::new(LambdaDef { params, body })))
    }

    fn parse_call(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_atom()?;
        if let Expr::Ident(ref name) = expr {
            if self.peek() == &TokenKind::ColonColon {
                let mut segments = vec![name.clone()];
                while self.peek() == &TokenKind::ColonColon {
                    self.advance();
                    match self.advance() {
                        TokenKind::Ident(seg) => segments.push(seg),
                        _ => return self.err_prev("expected name after '::'"),
                    }
                }
                let args = if self.peek() == &TokenKind::LParen {
                    Some(self.parse_arg_list()?)
                } else {
                    None
                };
                expr = if segments.len() == 2 {
                    let segment = segments.pop().unwrap();
                    let base = segments.pop().unwrap();
                    match args {
                        Some(a) => Expr::StaticCall(base, segment, a),
                        None => Expr::Qualified(base, segment),
                    }
                } else {
                    Expr::Path { segments, args }
                };
            } else if self.peek() == &TokenKind::LParen {
                self.advance();
                let mut args = Vec::new();
                if self.peek() != &TokenKind::RParen {
                    args.push(self.parse_expr()?);
                    while self.peek() == &TokenKind::Comma {
                        self.advance();
                        args.push(self.parse_expr()?);
                    }
                }
                self.expect(&TokenKind::RParen)?;
                expr = Expr::Call(name.clone(), args);
            }
        }
        loop {
            match self.peek() {
                TokenKind::LBracket => {
                    self.advance();
                    let index = self.parse_expr()?;
                    self.expect(&TokenKind::RBracket)?;
                    expr = Expr::Index(Box::new(expr), Box::new(index));
                }
                TokenKind::Dot => {
                    self.advance();
                    let field = match self.advance() {
                        TokenKind::Ident(name) => name,
                        other => return self.err_prev(format!("expected field name after '.', got {:?}", other)),
                    };
                    if self.peek() == &TokenKind::LParen {
                        let args = self.parse_arg_list()?;
                        expr = Expr::MethodCall(Box::new(expr), field, args);
                    } else {
                        expr = Expr::Field(Box::new(expr), field);
                    }
                }
                _ => break,
            }
        }
        Ok(expr)
    }

    pub(super) fn parse_arg_list(&mut self) -> Result<Vec<Expr>, Diagnostic> {
        self.expect(&TokenKind::LParen)?;
        let mut args = Vec::new();
        if self.peek() != &TokenKind::RParen {
            args.push(self.parse_expr()?);
            while self.peek() == &TokenKind::Comma {
                self.advance();
                args.push(self.parse_expr()?);
            }
        }
        self.expect(&TokenKind::RParen)?;
        Ok(args)
    }

    fn parse_atom(&mut self) -> Result<Expr, Diagnostic> {
        match self.peek().clone() {
            TokenKind::Number(n) => { self.advance(); Ok(Expr::Num(n)) }
            TokenKind::BigInt(i) => { self.advance(); Ok(Expr::BigInt(i)) }
            TokenKind::Rational(r) => { self.advance(); Ok(Expr::Rational(r)) }
            TokenKind::Spice(n, unit) => {
                self.advance();
                Ok(Expr::Spice(n, unit))
            }
            TokenKind::Str(s) => { self.advance(); Ok(Expr::Str(s)) }
            TokenKind::Bool(b) => { self.advance(); Ok(Expr::Bool(b)) }
            TokenKind::At => self.parse_cell_ref(),
            TokenKind::Ident(name) => {
                if name == "solve"
                    && self.tokens.get(self.pos + 1).map(|t| &t.kind) == Some(&TokenKind::Bang)
                    && self.tokens.get(self.pos + 2).map(|t| &t.kind) == Some(&TokenKind::LParen)
                {
                    return self.parse_solve_macro();
                }
                if self.tokens.get(self.pos + 1).map(|t| &t.kind) == Some(&TokenKind::Bang)
                    && self.tokens.get(self.pos + 2).map(|t| &t.kind) == Some(&TokenKind::LParen)
                {
                    self.advance();
                    self.advance();
                    return Ok(Expr::Ident(name));
                }
                self.advance();
                Ok(Expr::Ident(name))
            }
            TokenKind::LParen => {
                self.advance();
                let expr = self.parse_expr()?;
                self.expect(&TokenKind::RParen)?;
                Ok(expr)
            }
            TokenKind::LBracket => {
                self.advance();
                let mut items = Vec::new();
                if self.peek() != &TokenKind::RBracket {
                    items.push(self.parse_expr()?);
                    while self.peek() == &TokenKind::Comma {
                        self.advance();
                        items.push(self.parse_expr()?);
                    }
                }
                self.expect(&TokenKind::RBracket)?;
                Ok(Expr::Array(items))
            }
            TokenKind::LBrace => {
                self.advance();
                let mut fields: Vec<(String, Expr)> = Vec::new();
                while self.peek() != &TokenKind::RBrace {
                    let key = match self.advance() {
                        TokenKind::Ident(name) => name,
                        TokenKind::Str(s) => s,
                        other => return self.err_prev(format!("expected field name in struct literal, got {:?}", other)),
                    };
                    self.expect(&TokenKind::Colon)?;
                    let val = self.parse_expr()?;
                    fields.push((key, val));
                    if self.peek() == &TokenKind::Comma { self.advance(); }
                    else { break; }
                }
                self.expect(&TokenKind::RBrace)?;
                Ok(Expr::Struct(fields))
            }
            t => self.err_here(format!("unexpected token: {:?}", t)),
        }
    }
}
