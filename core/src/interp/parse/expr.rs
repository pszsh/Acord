use std::rc::Rc;

use crate::interp::ast::{CellRefTarget, Expr, LambdaDef, Op, Stmt};
use crate::interp::diagnostic::Diagnostic;
use crate::interp::tables::parse_cell_address;
use crate::interp::token::TokenKind;

use super::Parser;

impl Parser {
    pub fn parse_expr(&mut self) -> Result<Expr, Diagnostic> {
        crate::interp::stack::grown(|| self.parse_expr_inner())
    }

    fn parse_expr_inner(&mut self) -> Result<Expr, Diagnostic> {
        let left = self.parse_or()?;
        if self.peek() == &TokenKind::DotDot {
            self.advance();
            self.skip_newlines();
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
            self.skip_newlines();
            let right = self.parse_and()?;
            left = Expr::BinOp(Op::Or, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_comparison()?;
        while self.peek() == &TokenKind::And {
            self.advance();
            self.skip_newlines();
            let right = self.parse_comparison()?;
            left = Expr::BinOp(Op::And, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_pair(&mut self) -> Result<Expr, Diagnostic> {
        let first = self.parse_bit_or()?;
        let mut operands = vec![first];
        while self.peek() == &TokenKind::Pair {
            self.advance();
            self.skip_newlines();
            operands.push(self.parse_bit_or()?);
        }
        Ok(match operands.len() {
            1 => operands.pop().expect("one operand"),
            2 => {
                let im = operands.pop().expect("two operands");
                let re = operands.pop().expect("two operands");
                Expr::ComplexPair(Box::new(re), Box::new(im))
            }
            _ => Expr::Array(operands),
        })
    }

    fn parse_bit_or(&mut self) -> Result<Expr, Diagnostic> {
        self.parse_left_assoc(&[(TokenKind::Pipe, Op::BitOr)], Self::parse_xor)
    }

    fn parse_xor(&mut self) -> Result<Expr, Diagnostic> {
        self.parse_left_assoc(&[(TokenKind::Xor, Op::Xor)], Self::parse_bit_and)
    }

    fn parse_bit_and(&mut self) -> Result<Expr, Diagnostic> {
        self.parse_left_assoc(&[(TokenKind::Amp, Op::BitAnd)], Self::parse_shift)
    }

    fn parse_shift(&mut self) -> Result<Expr, Diagnostic> {
        self.parse_left_assoc(&[(TokenKind::Shl, Op::Shl), (TokenKind::Shr, Op::Shr)], Self::parse_additive)
    }

    fn parse_left_assoc(
        &mut self,
        ops: &[(TokenKind, Op)],
        operand: fn(&mut Self) -> Result<Expr, Diagnostic>,
    ) -> Result<Expr, Diagnostic> {
        let mut left = operand(self)?;
        while let Some(&(_, op)) = ops.iter().find(|(kind, _)| self.peek() == kind) {
            self.advance();
            self.skip_newlines();
            let right = operand(self)?;
            left = Expr::BinOp(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, Diagnostic> {
        let mut left = self.parse_pair()?;
        loop {
            if self.peek() == &TokenKind::Is {
                self.advance();
                self.skip_newlines();
                let type_name = match self.advance() {
                    TokenKind::Ident(t) => t,
                    TokenKind::Struct => "struct".to_string(),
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
            self.skip_newlines();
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
            self.skip_newlines();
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
            self.skip_newlines();
            let right = self.parse_power()?;
            left = Expr::BinOp(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_power(&mut self) -> Result<Expr, Diagnostic> {
        let base = self.parse_unary()?;
        if self.peek() == &TokenKind::Caret {
            self.advance();
            self.skip_newlines();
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
            TokenKind::Bang | TokenKind::Not => {
                let op = match (self.advance(), self.rust_line) {
                    (TokenKind::Bang, true) => Op::BitNot,
                    _ => Op::Not,
                };
                self.skip_newlines();
                let expr = self.parse_unary()?;
                Ok(Expr::UnaryOp(op, Box::new(expr)))
            }
            TokenKind::Minus => {
                self.advance();
                self.skip_newlines();
                let expr = self.parse_unary()?;
                Ok(Expr::UnaryOp(Op::Neg, Box::new(expr)))
            }
            TokenKind::Tilde => {
                self.advance();
                self.skip_newlines();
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
        Ok(Expr::Lambda(Rc::new(LambdaDef::new(params, body))))
    }

    fn parse_type_args(&mut self) -> Result<Vec<String>, Diagnostic> {
        self.advance();
        let mut out = Vec::new();
        let mut current = String::new();
        let mut depth = 1usize;
        loop {
            match self.advance() {
                TokenKind::Lt => {
                    depth += 1;
                    current.push('<');
                }
                TokenKind::Gt => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    current.push('>');
                }
                TokenKind::Shr if depth == 2 => {
                    current.push('>');
                    break;
                }
                TokenKind::Shr if depth > 2 => {
                    depth -= 2;
                    current.push_str(">>");
                }
                TokenKind::Comma if depth == 1 => {
                    out.push(std::mem::take(&mut current));
                }
                TokenKind::Comma => current.push_str(", "),
                TokenKind::ColonColon => current.push_str("::"),
                TokenKind::Ident(name) => current.push_str(&name),
                TokenKind::LBracket => current.push('['),
                TokenKind::RBracket => current.push(']'),
                _ => return self.err_prev("expected a type name inside '::<...>'"),
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
        if out.is_empty() {
            return self.err_prev("'::<>' needs at least one type");
        }
        Ok(out)
    }

    fn parse_call(&mut self) -> Result<Expr, Diagnostic> {
        let mut expr = self.parse_atom()?;
        if let Expr::Ident(ref name) = expr {
            if self.peek() == &TokenKind::ColonColon {
                let mut segments = vec![name.clone()];
                let mut type_args = Vec::new();
                while self.peek() == &TokenKind::ColonColon {
                    self.advance();
                    if self.peek() == &TokenKind::Lt {
                        type_args = self.parse_type_args()?;
                        break;
                    }
                    match self.advance() {
                        TokenKind::Ident(seg) => segments.push(seg),
                        _ => return self.err_prev("expected name or '<' after '::'"),
                    }
                }
                let args = if self.peek() == &TokenKind::LParen {
                    Some(self.parse_arg_list()?)
                } else {
                    None
                };
                if !type_args.is_empty()
                    && segments.first().map(|s| s.as_str()) != Some("crate")
                {
                    return self.err_prev(
                        "a type argument names a foreign signature, which only a 'crate::' path has",
                    );
                }
                expr = if segments.len() == 2 && type_args.is_empty() {
                    let segment = segments.pop().unwrap();
                    let base = segments.pop().unwrap();
                    match args {
                        Some(a) => Expr::StaticCall(base, segment, a),
                        None => Expr::Qualified(base, segment),
                    }
                } else {
                    Expr::Path { segments, type_args, args }
                };
            } else if self.peek() == &TokenKind::LParen {
                let args = self.parse_arg_list()?;
                expr = Expr::Call(name.clone(), args);
            }
        }
        loop {
            if self.peek() == &TokenKind::Newline && self.kind_past_newlines() == &TokenKind::Dot {
                self.skip_newlines();
            }
            match self.peek() {
                TokenKind::LBracket => {
                    self.advance();
                    self.enter_group();
                    let index = self.parse_expr()?;
                    self.expect(&TokenKind::RBracket)?;
                    self.leave_group();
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
        self.enter_group();
        let mut args = Vec::new();
        if self.peek() != &TokenKind::RParen {
            args.push(self.parse_expr()?);
            while self.peek() == &TokenKind::Comma {
                self.advance();
                args.push(self.parse_expr()?);
            }
        }
        self.expect(&TokenKind::RParen)?;
        self.leave_group();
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
            TokenKind::If => self.parse_if_value(),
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
                self.enter_group();
                let expr = self.parse_expr()?;
                self.expect(&TokenKind::RParen)?;
                self.leave_group();
                Ok(expr)
            }
            TokenKind::LBracket => {
                self.advance();
                self.enter_group();
                let mut items = Vec::new();
                if self.peek() != &TokenKind::RBracket {
                    items.push(self.parse_expr()?);
                    while self.peek() == &TokenKind::Comma {
                        self.advance();
                        items.push(self.parse_expr()?);
                    }
                }
                self.expect(&TokenKind::RBracket)?;
                self.leave_group();
                Ok(Expr::Array(items))
            }
            TokenKind::LBrace => {
                self.advance();
                self.enter_group();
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
                self.leave_group();
                Ok(Expr::Struct(fields))
            }
            t => self.err_here(format!("unexpected token: {:?}", t)),
        }
    }
}

fn parsed(source: &str) -> Result<Vec<Stmt>, String> {
    super::parse_program(source).map_err(|d| d.message)
}

fn named(name: &str) -> Box<Expr> {
    Box::new(Expr::Ident(name.to_string()))
}

fn masked_against_zero() -> Result<Vec<Stmt>, String> {
    let masked = Expr::BinOp(Op::BitAnd, named("x"), named("mask"));
    Ok(vec![Stmt::ExprStmt(Expr::BinOp(Op::Eq, Box::new(masked), Box::new(Expr::Num(0.0))))])
}

#[sapling::seed(parse_bit_or)]
fn a_bitwise_and_binds_tighter_than_a_comparison() -> Result<(), String> {
    crate::interp::is(parsed("x & mask == 0"), masked_against_zero(), "x & mask == 0")
}

#[sapling::breaks(a_bitwise_and_binds_tighter_than_a_comparison)]
fn a_logical_and_binds_looser_than_a_comparison() -> Result<(), String> {
    crate::interp::is(parsed("x && mask == 0"), masked_against_zero(), "x && mask == 0")
}

fn closure_body(source: &str) -> Result<Vec<Stmt>, String> {
    match parsed(source)?.as_slice() {
        [Stmt::ExprStmt(Expr::Call(_, args))] => match args.as_slice() {
            [Expr::Lambda(def)] => Ok(def.body.clone()),
            other => Err(format!("{source}: the argument is {other:?}, not one closure")),
        },
        other => Err(format!("{source}: parsed as {other:?}, not one call")),
    }
}

#[sapling::seed(parse_bit_or)]
fn a_bar_after_a_value_is_bitwise_or_inside_a_closure() -> Result<(), String> {
    let wanted = vec![Stmt::Return(Expr::BinOp(Op::BitOr, named("x"), Box::new(Expr::Num(1.0))))];
    crate::interp::is(closure_body("f(|x| x | 1)"), Ok(wanted), "the body of |x| x | 1")
}

#[sapling::breaks(a_bar_after_a_value_is_bitwise_or_inside_a_closure)]
fn a_double_bar_after_a_value_is_logical_or_inside_a_closure() -> Result<(), String> {
    let wanted = vec![Stmt::Return(Expr::BinOp(Op::BitOr, named("x"), Box::new(Expr::Num(1.0))))];
    crate::interp::is(closure_body("f(|x| x || 1)"), Ok(wanted), "the body of |x| x || 1")
}

fn turbofish_types(source: &str) -> Result<Vec<String>, String> {
    match parsed(source)?.as_slice() {
        [Stmt::ExprStmt(Expr::Path { type_args, .. })] => Ok(type_args.clone()),
        other => Err(format!("{source}: parsed as {other:?}, not one path")),
    }
}

#[sapling::seed(parse_type_args)]
fn a_turbofish_closing_on_a_shift_closes_two_levels() -> Result<(), String> {
    crate::interp::is(turbofish_types("crate::f::<Vec<Vec<i64>>>(1)"), Ok(vec!["Vec<Vec<i64>>".to_string()]), "the type argument")
}

#[sapling::breaks(a_turbofish_closing_on_a_shift_closes_two_levels)]
fn a_turbofish_with_one_closer_too_many_is_refused() -> Result<(), String> {
    crate::interp::is(turbofish_types("crate::f::<Vec<Vec<i64>>>>(1)"), Ok(vec!["Vec<Vec<i64>>".to_string()]), "the type argument")
}
