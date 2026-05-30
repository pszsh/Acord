use crate::interp::ast::{is_lvalue, CellRefTarget, Expr, Stmt};
use crate::interp::token::Token;

use super::Parser;

impl Parser {
    pub fn parse_stmt(&mut self) -> Result<Stmt, String> {
        self.skip_newlines();
        // hooks claim statement shapes first.
        for hook_idx in 0..self.hooks.len() {
            let hook = self.hooks[hook_idx].clone();
            let saved = self.pos;
            if let Some(result) = hook.try_parse_stmt(self) {
                return result;
            }
            self.pos = saved;
        }
        match self.peek().clone() {
            Token::Let => self.parse_let(),
            Token::While => self.parse_while(),
            Token::If => self.parse_if(),
            Token::For => self.parse_for(),
            Token::Return => self.parse_return(),
            Token::Fn => self.parse_fn_def(),
            Token::Use => self.parse_use(),
            Token::Trait => self.parse_trait_def(),
            Token::Impl => self.parse_impl_block(),
            Token::At => {
                let saved = self.pos;
                let cref = self.parse_cell_ref()?;
                if self.peek() == &Token::Eq {
                    self.advance();
                    let value = self.parse_expr()?;
                    self.skip_newlines();
                    return match cref {
                        Expr::CellRef { block, table: Some(table), target: CellRefTarget::Cell(col, row) } => {
                            Ok(Stmt::CellAssign { block, table, cell: (col, row), value })
                        }
                        Expr::CellRef { target: CellRefTarget::Whole, .. } => {
                            Err("cannot assign to a whole table — use @Table:A1 = ... to write a single cell".into())
                        }
                        Expr::CellRef { target: CellRefTarget::Range(..), .. } => {
                            Err("cannot assign to a range — use @Table:A1 = ... for a single cell".into())
                        }
                        _ => Err("cell assignment requires @Table:A1 = ... form".into()),
                    };
                }
                self.pos = saved;
                let expr = self.parse_expr()?;
                self.skip_newlines();
                Ok(Stmt::ExprStmt(expr))
            }
            Token::Ident(_) => {
                let saved = self.pos;
                if let Token::Ident(name) = self.advance() {
                    if self.peek() == &Token::LParen {
                        let paren_saved = self.pos;
                        self.advance();
                        let mut params = Vec::new();
                        let mut valid = true;
                        if self.peek() != &Token::RParen {
                            match self.peek() {
                                Token::Ident(_) => {
                                    if let Token::Ident(p) = self.advance() { params.push(p); }
                                    while self.peek() == &Token::Comma {
                                        self.advance();
                                        if let Token::Ident(p) = self.advance() {
                                            params.push(p);
                                        } else {
                                            valid = false;
                                            break;
                                        }
                                    }
                                }
                                _ => { valid = false; }
                            }
                        }
                        if valid && self.peek() == &Token::RParen {
                            self.advance();
                            if self.peek() == &Token::Eq {
                                self.advance();
                                let body_expr = self.parse_expr()?;
                                self.skip_newlines();
                                let typed_params: Vec<(String, Option<String>)> =
                                    params.into_iter().map(|p| (p, None)).collect();
                                return Ok(Stmt::FnDef {
                                    name,
                                    params: typed_params,
                                    return_type: None,
                                    body: vec![Stmt::ExprStmt(body_expr)],
                                });
                            }
                        }
                        self.pos = paren_saved;
                    }
                    if self.peek() == &Token::Eq {
                        self.advance();
                        let expr = self.parse_expr()?;
                        self.skip_newlines();
                        return Ok(Stmt::Assign(name, expr));
                    }
                }
                self.pos = saved;
                let expr = self.parse_expr()?;
                if self.peek() == &Token::Eq && is_lvalue(&expr) {
                    self.advance();
                    let rhs = self.parse_expr()?;
                    self.skip_newlines();
                    if let Expr::Ident(name) = expr {
                        return Ok(Stmt::Assign(name, rhs));
                    }
                    return Ok(Stmt::PathAssign(expr, rhs));
                }
                self.skip_newlines();
                Ok(Stmt::ExprStmt(expr))
            }
            _ => {
                let expr = self.parse_expr()?;
                self.skip_newlines();
                Ok(Stmt::ExprStmt(expr))
            }
        }
    }

    fn parse_let(&mut self) -> Result<Stmt, String> {
        self.expect(&Token::Let)?;
        let name = match self.advance() {
            Token::Ident(n) => n,
            t => return Err(format!("expected identifier after 'let', got {:?}", t)),
        };
        if self.peek() == &Token::LParen {
            return self.parse_let_with_params(name);
        }
        let type_ann = if self.peek() == &Token::Colon {
            self.advance();
            match self.advance() {
                Token::Ident(t) => Some(t),
                t => return Err(format!("expected type name after ':', got {:?}", t)),
            }
        } else {
            None
        };
        self.expect(&Token::Eq)?;
        let expr = self.parse_expr()?;
        self.skip_newlines();
        Ok(Stmt::Let(name, type_ann, expr))
    }

    fn parse_let_with_params(&mut self, name: String) -> Result<Stmt, String> {
        self.expect(&Token::LParen)?;
        let mut params = Vec::new();
        if self.peek() != &Token::RParen {
            match self.advance() {
                Token::Ident(p) => params.push(p),
                t => return Err(format!("expected parameter name, got {:?}", t)),
            }
            while self.peek() == &Token::Comma {
                self.advance();
                match self.advance() {
                    Token::Ident(p) => params.push(p),
                    t => return Err(format!("expected parameter name, got {:?}", t)),
                }
            }
        }
        self.expect(&Token::RParen)?;
        self.expect(&Token::Eq)?;
        let rhs = self.parse_expr()?;

        let is_where = matches!(self.peek(), Token::Ident(w) if w == "where");
        if is_where {
            let target_var = match rhs {
                Expr::Ident(s) => s,
                _ => return Err("expected a single target variable before 'where'".into()),
            };
            self.advance();
            let source_fn = match self.advance() {
                Token::Ident(n) => n,
                t => return Err(format!("expected source function name after 'where', got {:?}", t)),
            };
            self.expect(&Token::LParen)?;
            let mut source_args = Vec::new();
            if self.peek() != &Token::RParen {
                match self.advance() {
                    Token::Ident(a) => source_args.push(a),
                    t => return Err(format!("expected argument name, got {:?}", t)),
                }
                while self.peek() == &Token::Comma {
                    self.advance();
                    match self.advance() {
                        Token::Ident(a) => source_args.push(a),
                        t => return Err(format!("expected argument name, got {:?}", t)),
                    }
                }
            }
            self.expect(&Token::RParen)?;
            self.expect(&Token::Eq)?;
            let result_var = match self.advance() {
                Token::Ident(n) => n,
                t => return Err(format!("expected result variable after '=', got {:?}", t)),
            };
            self.skip_newlines();
            return Ok(Stmt::SolveDef {
                name,
                params,
                target_var,
                source_fn,
                source_args,
                result_var,
            });
        }

        self.skip_newlines();
        let typed_params: Vec<(String, Option<String>)> =
            params.into_iter().map(|p| (p, None)).collect();
        Ok(Stmt::FnDef {
            name,
            params: typed_params,
            return_type: None,
            body: vec![Stmt::ExprStmt(rhs)],
        })
    }

    fn parse_while(&mut self) -> Result<Stmt, String> {
        self.expect(&Token::While)?;
        let has_paren = if self.peek() == &Token::LParen {
            self.advance();
            true
        } else {
            false
        };
        let cond = self.parse_expr()?;
        if has_paren {
            self.expect(&Token::RParen)?;
        }
        self.skip_newlines();
        let body = self.parse_block()?;
        Ok(Stmt::While(cond, body))
    }

    fn parse_if(&mut self) -> Result<Stmt, String> {
        self.expect(&Token::If)?;
        let has_paren = if self.peek() == &Token::LParen {
            self.advance();
            true
        } else {
            false
        };
        let cond = self.parse_expr()?;
        if has_paren {
            self.expect(&Token::RParen)?;
        }
        self.skip_newlines();
        let then_body = self.parse_block()?;
        self.skip_newlines();
        let else_body = if self.peek() == &Token::Else {
            self.advance();
            self.skip_newlines();
            if self.peek() == &Token::If {
                Some(vec![self.parse_if()?])
            } else {
                Some(self.parse_block()?)
            }
        } else {
            None
        };
        Ok(Stmt::IfElse(cond, then_body, else_body))
    }

    fn parse_for(&mut self) -> Result<Stmt, String> {
        self.expect(&Token::For)?;
        let var = match self.advance() {
            Token::Ident(n) => n,
            t => return Err(format!("expected loop variable, got {:?}", t)),
        };
        self.expect(&Token::In)?;
        let iter = self.parse_expr()?;
        self.skip_newlines();
        let body = self.parse_block()?;
        Ok(Stmt::ForLoop(var, iter, body))
    }

    fn parse_return(&mut self) -> Result<Stmt, String> {
        self.expect(&Token::Return)?;
        if matches!(self.peek(), Token::Newline | Token::Eof | Token::RBrace) {
            return Ok(Stmt::Return(Expr::Bool(false)));
        }
        let expr = self.parse_expr()?;
        self.skip_newlines();
        Ok(Stmt::Return(expr))
    }

    pub(crate) fn parse_use(&mut self) -> Result<Stmt, String> {
        self.expect(&Token::Use)?;
        let module = match self.advance() {
            Token::Ident(name) => name,
            other => return Err(format!("expected module name after 'use', got {:?}", other)),
        };
        let item = if self.peek() == &Token::ColonColon {
            self.advance();
            match self.advance() {
                Token::Ident(name) => Some(name),
                Token::Star => Some("*".to_string()),
                other => return Err(format!("expected item name after '::', got {:?}", other)),
            }
        } else {
            None
        };
        self.skip_newlines();
        Ok(Stmt::Use(module, item))
    }

    fn parse_trait_def(&mut self) -> Result<Stmt, String> {
        self.expect(&Token::Trait)?;
        let name = match self.advance() {
            Token::Ident(n) => n,
            other => return Err(format!("expected trait name, got {:?}", other)),
        };
        self.skip_newlines();
        self.expect(&Token::LBrace)?;
        self.skip_newlines();
        let mut methods = Vec::new();
        while self.peek() != &Token::RBrace && self.peek() != &Token::Eof {
            if self.peek() == &Token::Fn {
                self.advance();
                match self.advance() {
                    Token::Ident(m) => methods.push(m),
                    other => return Err(format!("expected method name in trait, got {:?}", other)),
                }
                // skip signature: consume until newline or {
                while !matches!(self.peek(), Token::Newline | Token::LBrace | Token::Eof) {
                    self.advance();
                }
                // skip body if present
                if self.peek() == &Token::LBrace {
                    let mut depth = 1;
                    self.advance();
                    while depth > 0 && self.peek() != &Token::Eof {
                        match self.advance() {
                            Token::LBrace => depth += 1,
                            Token::RBrace => depth -= 1,
                            _ => {}
                        }
                    }
                }
            }
            self.skip_newlines();
        }
        self.expect(&Token::RBrace)?;
        self.skip_newlines();
        Ok(Stmt::TraitDef { name, methods })
    }

    fn parse_impl_block(&mut self) -> Result<Stmt, String> {
        self.expect(&Token::Impl)?;
        let first_name = match self.advance() {
            Token::Ident(n) => n,
            other => return Err(format!("expected type name after 'impl', got {:?}", other)),
        };
        // impl Trait for Type  OR  impl Type
        let (type_name, trait_name) = if self.peek() == &Token::For {
            self.advance();
            let tn = match self.advance() {
                Token::Ident(n) => n,
                other => return Err(format!("expected type name after 'for', got {:?}", other)),
            };
            (tn, Some(first_name))
        } else {
            (first_name, None)
        };
        self.skip_newlines();
        self.expect(&Token::LBrace)?;
        self.skip_newlines();
        let mut methods = Vec::new();
        while self.peek() != &Token::RBrace && self.peek() != &Token::Eof {
            if self.peek() == &Token::Fn {
                methods.push(self.parse_fn_def()?);
            } else {
                self.skip_newlines();
                if self.peek() != &Token::Fn && self.peek() != &Token::RBrace {
                    self.advance();
                }
            }
        }
        self.expect(&Token::RBrace)?;
        self.skip_newlines();
        Ok(Stmt::ImplBlock { type_name, trait_name, methods })
    }

    pub(super) fn parse_fn_def(&mut self) -> Result<Stmt, String> {
        self.expect(&Token::Fn)?;
        let name = match self.advance() {
            Token::Ident(n) => n,
            t => return Err(format!("expected function name, got {:?}", t)),
        };
        self.expect(&Token::LParen)?;
        let mut params: Vec<(String, Option<String>)> = Vec::new();
        if self.peek() != &Token::RParen {
            params.push(self.parse_typed_param()?);
            while self.peek() == &Token::Comma {
                self.advance();
                params.push(self.parse_typed_param()?);
            }
        }
        self.expect(&Token::RParen)?;
        let return_type = if self.peek() == &Token::Arrow {
            self.advance();
            match self.advance() {
                Token::Ident(t) => Some(t),
                t => return Err(format!("expected return type after '->', got {:?}", t)),
            }
        } else {
            None
        };
        self.skip_newlines();
        let body = self.parse_block()?;
        Ok(Stmt::FnDef { name, params, return_type, body })
    }

    fn parse_typed_param(&mut self) -> Result<(String, Option<String>), String> {
        let name = match self.advance() {
            Token::Ident(p) => p,
            t => return Err(format!("expected parameter name, got {:?}", t)),
        };
        let ty = if self.peek() == &Token::Colon {
            self.advance();
            match self.advance() {
                Token::Ident(t) => Some(t),
                t => return Err(format!("expected type after ':', got {:?}", t)),
            }
        } else {
            None
        };
        Ok((name, ty))
    }
}
