use crate::interp::ast::{CellRefTarget, Expr, Op};
use crate::interp::tables::parse_cell_address;
use crate::interp::token::Token;

use super::Parser;

impl Parser {
    pub fn parse_expr(&mut self) -> Result<Expr, String> {
        let left = self.parse_or()?;
        if self.peek() == &Token::DotDot {
            self.advance();
            let right = self.parse_or()?;
            return Ok(Expr::Range(Box::new(left), Box::new(right)));
        }
        if self.peek() == &Token::Colon {
            if let Expr::Ident(ref start_name) = left {
                if let Some((c0, r0)) = parse_cell_address(start_name) {
                    let saved = self.pos;
                    self.advance();
                    if let Token::Ident(end_name) = self.peek().clone() {
                        if let Some((c1, r1)) = parse_cell_address(&end_name) {
                            self.advance();
                            return Ok(Expr::CellRef {
                                block: None,
                                table: None,
                                target: CellRefTarget::Range(c0, r0, c1, r1),
                            });
                        }
                    }
                    self.pos = saved;
                }
            }
        }
        Ok(left)
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_and()?;
        while self.peek() == &Token::Or {
            self.advance();
            let right = self.parse_and()?;
            left = Expr::BinOp(Op::Or, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_comparison()?;
        while self.peek() == &Token::And {
            self.advance();
            let right = self.parse_comparison()?;
            left = Expr::BinOp(Op::And, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_additive()?;
        loop {
            if self.peek() == &Token::Is {
                self.advance();
                let type_name = match self.advance() {
                    Token::Ident(t) => t,
                    t => {
                        return Err(format!(
                            "expected type name after 'is', got {:?}",
                            t
                        ));
                    }
                };
                left = Expr::IsCheck(Box::new(left), type_name);
                continue;
            }
            let op = match self.peek() {
                Token::EqEq => Op::Eq,
                Token::BangEq => Op::Neq,
                Token::Lt => Op::Lt,
                Token::Gt => Op::Gt,
                Token::LtEq => Op::Lte,
                Token::GtEq => Op::Gte,
                _ => break,
            };
            self.advance();
            let right = self.parse_additive()?;
            left = Expr::BinOp(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_additive(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_multiplicative()?;
        loop {
            let op = match self.peek() {
                Token::Plus => Op::Add,
                Token::Minus => Op::Sub,
                _ => break,
            };
            self.advance();
            let right = self.parse_multiplicative()?;
            left = Expr::BinOp(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, String> {
        let mut left = self.parse_power()?;
        loop {
            let op = match self.peek() {
                Token::Star => Op::Mul,
                Token::Slash => Op::Div,
                Token::Percent => Op::Mod,
                _ => break,
            };
            self.advance();
            let right = self.parse_power()?;
            left = Expr::BinOp(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_power(&mut self) -> Result<Expr, String> {
        let base = self.parse_unary()?;
        if self.peek() == &Token::Caret {
            self.advance();
            let exp = self.parse_power()?;
            Ok(Expr::BinOp(Op::Pow, Box::new(base), Box::new(exp)))
        } else {
            Ok(base)
        }
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        match self.peek() {
            Token::Bang => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::UnaryOp(Op::Not, Box::new(expr)))
            }
            Token::Minus => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::UnaryOp(Op::Neg, Box::new(expr)))
            }
            Token::Tilde => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::UnaryOp(Op::Strip, Box::new(expr)))
            }
            _ => self.parse_call(),
        }
    }

    fn parse_call(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_atom()?;
        if let Expr::Ident(ref name) = expr {
            if self.peek() == &Token::ColonColon {
                let type_name = name.clone();
                self.advance();
                if let Token::Ident(segment) = self.advance() {
                    if self.peek() == &Token::LParen {
                        let args = self.parse_arg_list()?;
                        expr = Expr::StaticCall(type_name, segment, args);
                    } else {
                        expr = Expr::Qualified(type_name, segment);
                    }
                } else {
                    return Err("expected method name after '::'".into());
                }
            } else if self.peek() == &Token::LParen {
                self.advance();
                let mut args = Vec::new();
                if self.peek() != &Token::RParen {
                    args.push(self.parse_expr()?);
                    while self.peek() == &Token::Comma {
                        self.advance();
                        args.push(self.parse_expr()?);
                    }
                }
                self.expect(&Token::RParen)?;
                expr = Expr::Call(name.clone(), args);
            }
        }
        loop {
            match self.peek() {
                Token::LBracket => {
                    self.advance();
                    let index = self.parse_expr()?;
                    self.expect(&Token::RBracket)?;
                    expr = Expr::Index(Box::new(expr), Box::new(index));
                }
                Token::Dot => {
                    self.advance();
                    let field = match self.advance() {
                        Token::Ident(name) => name,
                        other => return Err(format!("expected field name after '.', got {:?}", other)),
                    };
                    if self.peek() == &Token::LParen {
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

    pub(super) fn parse_arg_list(&mut self) -> Result<Vec<Expr>, String> {
        self.expect(&Token::LParen)?;
        let mut args = Vec::new();
        if self.peek() != &Token::RParen {
            args.push(self.parse_expr()?);
            while self.peek() == &Token::Comma {
                self.advance();
                args.push(self.parse_expr()?);
            }
        }
        self.expect(&Token::RParen)?;
        Ok(args)
    }

    fn parse_atom(&mut self) -> Result<Expr, String> {
        match self.peek().clone() {
            Token::Number(n) => { self.advance(); Ok(Expr::Num(n)) }
            Token::Spice(n, unit) => {
                self.advance();
                Ok(Expr::Spice(n, unit))
            }
            Token::Str(s) => { self.advance(); Ok(Expr::Str(s)) }
            Token::Bool(b) => { self.advance(); Ok(Expr::Bool(b)) }
            Token::At => self.parse_cell_ref(),
            Token::Ident(name) => {
                if name == "solve"
                    && self.tokens.get(self.pos + 1) == Some(&Token::Bang)
                    && self.tokens.get(self.pos + 2) == Some(&Token::LParen)
                {
                    return self.parse_solve_macro();
                }
                // name!(...) desugars to name(...); bang consumed and discarded.
                if self.tokens.get(self.pos + 1) == Some(&Token::Bang)
                    && self.tokens.get(self.pos + 2) == Some(&Token::LParen)
                {
                    self.advance();
                    self.advance();
                    return Ok(Expr::Ident(name));
                }
                self.advance();
                Ok(Expr::Ident(name))
            }
            Token::LParen => {
                self.advance();
                let expr = self.parse_expr()?;
                self.expect(&Token::RParen)?;
                Ok(expr)
            }
            Token::LBracket => {
                self.advance();
                let mut items = Vec::new();
                if self.peek() != &Token::RBracket {
                    items.push(self.parse_expr()?);
                    while self.peek() == &Token::Comma {
                        self.advance();
                        items.push(self.parse_expr()?);
                    }
                }
                self.expect(&Token::RBracket)?;
                Ok(Expr::Array(items))
            }
            Token::LBrace => {
                self.advance();
                let mut fields: Vec<(String, Expr)> = Vec::new();
                while self.peek() != &Token::RBrace {
                    let key = match self.advance() {
                        Token::Ident(name) => name,
                        Token::Str(s) => s,
                        other => return Err(format!("expected field name in struct literal, got {:?}", other)),
                    };
                    self.expect(&Token::Colon)?;
                    let val = self.parse_expr()?;
                    fields.push((key, val));
                    if self.peek() == &Token::Comma { self.advance(); }
                    else { break; }
                }
                self.expect(&Token::RBrace)?;
                Ok(Expr::Struct(fields))
            }
            t => Err(format!("unexpected token: {:?}", t)),
        }
    }
}
