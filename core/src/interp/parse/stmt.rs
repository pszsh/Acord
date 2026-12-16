use crate::interp::ast::{is_lvalue, CellRefTarget, Doc, Expr, Stmt};
use crate::interp::diagnostic::Diagnostic;
use crate::interp::token::TokenKind;

use super::Parser;

impl Parser {
    pub fn parse_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        self.skip_newlines();
        let doc = self.take_doc();
        Ok(self.parse_undocumented_stmt()?.with_doc_text(doc))
    }

    fn parse_undocumented_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        for at in 0..self.syntax.len() {
            let grammar = self.syntax[at].clone();
            let saved = self.pos;
            let depth = self.group_depth;
            if let Some(result) = grammar.syntax.statement(self) {
                if result.is_ok() && self.pos == saved {
                    return Err(format!("the extension '{}' parsed a statement from no tokens", grammar.owner).into());
                }
                return result.map_err(Into::into);
            }
            self.pos = saved;
            self.group_depth = depth;
        }
        match self.peek().clone() {
            TokenKind::Let => self.parse_let(),
            TokenKind::Const => self.parse_const(),
            TokenKind::While => self.parse_while(),
            TokenKind::If => self.parse_if(),
            TokenKind::For => self.parse_for(),
            TokenKind::Return => self.parse_return(),
            TokenKind::Fn => self.parse_fn_def(),
            TokenKind::Use => self.parse_use(),
            TokenKind::Ident(word) if (word == "enable" || word == "disable") && self.names_an_enable() => {
                self.parse_enable()
            }
            TokenKind::Trait => self.parse_trait_def(),
            TokenKind::Impl => self.parse_impl_block(),
            TokenKind::Struct => self.parse_struct_def(),
            TokenKind::Enum => self.parse_enum_def(),
            TokenKind::Pub => self.parse_public(),
            TokenKind::At => {
                let saved = self.pos;
                let cref = self.parse_cell_ref()?;
                if self.peek() == &TokenKind::Eq {
                    self.advance();
                    let value = self.parse_expr()?;
                    self.skip_newlines();
                    return match &cref {
                        Expr::CellRef { block, table: Some(table), target: CellRefTarget::Cell(col, row) } => {
                            Ok(Stmt::CellAssign { block: block.clone(), table: table.clone(), cell: (*col, *row), value })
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
            TokenKind::Ident(_) => {
                let saved = self.pos;
                if let TokenKind::Ident(name) = self.advance() {
                    if self.peek() == &TokenKind::LParen {
                        let paren_saved = self.pos;
                        self.advance();
                        let mut params = Vec::new();
                        let mut members: Vec<(String, String)> = Vec::new();
                        let mut valid = true;
                        if self.peek() != &TokenKind::RParen {
                            match self.peek() {
                                TokenKind::Ident(_) => {
                                    if let TokenKind::Ident(p) = self.advance() {
                                        self.note_member(&p, &mut members);
                                        params.push(p);
                                    }
                                    while self.peek() == &TokenKind::Comma {
                                        self.advance();
                                        if let TokenKind::Ident(p) = self.advance() {
                                            self.note_member(&p, &mut members);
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
                        if valid && self.peek() == &TokenKind::RParen {
                            self.advance();
                            if self.peek() == &TokenKind::Eq {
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
                                    doc: Doc { members, ..Doc::default() },
                                    public: false,
                                });
                            }
                        }
                        self.pos = paren_saved;
                    }
                    if self.peek() == &TokenKind::Eq {
                        self.advance();
                        self.skip_newlines();
                        let expr = self.parse_expr()?;
                        self.skip_newlines();
                        return Ok(Stmt::Assign(name, expr));
                    }
                }
                self.pos = saved;
                let expr = self.parse_expr()?;
                if let TokenKind::CompoundAssign(op) = self.peek().clone()
                    && is_lvalue(&expr)
                {
                    let target_end = self.pos;
                    self.advance();
                    self.skip_newlines();
                    let rhs_start = self.pos;
                    let rhs = self.parse_expr()?;
                    let op = self.on_this_line(op, saved..target_end, rhs_start..self.pos);
                    let value = Expr::BinOp(op, Box::new(expr.clone()), Box::new(rhs));
                    self.skip_newlines();
                    return Ok(match &expr {
                        Expr::Ident(name) => Stmt::Assign(name.clone(), value),
                        _ => Stmt::PathAssign(expr, value),
                    });
                }
                if self.peek() == &TokenKind::Eq && is_lvalue(&expr) {
                    self.advance();
                    self.skip_newlines();
                    let rhs = self.parse_expr()?;
                    self.skip_newlines();
                    if let Expr::Ident(name) = &expr {
                        return Ok(Stmt::Assign(name.clone(), rhs));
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

    fn parse_let(&mut self) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::Let)?;
        let name = match self.advance() {
            TokenKind::Ident(n) => n,
            t => return self.err_prev(format!("expected identifier after 'let', got {}", t)),
        };
        if self.peek() == &TokenKind::LParen {
            return self.parse_let_with_params(name);
        }
        let (type_ann, expr) = self.parse_binding(&name)?;
        Ok(Stmt::Let(name, type_ann, expr))
    }

    fn parse_const(&mut self) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::Const)?;
        let name = match self.advance() {
            TokenKind::Ident(n) => n,
            t => return self.err_prev(format!("expected identifier after 'const', got {}", t)),
        };
        let (type_ann, expr) = self.parse_binding(&name)?;
        Ok(Stmt::Const(name, type_ann, expr))
    }

    fn parse_binding(&mut self, name: &str) -> Result<(Option<String>, Expr), Diagnostic> {
        let type_ann = if self.peek() == &TokenKind::Colon {
            self.advance();
            Some(self.parse_type_name()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq)?;
        self.skip_newlines();
        let start = self.pos;
        let expr = self.parse_expr()?;
        let float = match type_ann.as_deref() {
            Some(ty) => super::floats::is_float_type(ty),
            None => self.shows_a_float(start..self.pos),
        };
        self.floats.bind(name, float);
        self.note_local(name);
        self.skip_newlines();
        Ok((type_ann, expr))
    }

    fn parse_let_with_params(&mut self, name: String) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::LParen)?;
        let mut params = Vec::new();
        let mut members: Vec<(String, String)> = Vec::new();
        if self.peek() != &TokenKind::RParen {
            loop {
                match self.advance() {
                    TokenKind::Ident(p) => {
                        self.note_member(&p, &mut members);
                        params.push(p);
                    }
                    t => return self.err_prev(format!("expected parameter name, got {}", t)),
                }
                if self.peek() != &TokenKind::Comma {
                    break;
                }
                self.advance();
            }
        }
        self.expect(&TokenKind::RParen)?;
        self.expect(&TokenKind::Eq)?;
        let rhs = self.parse_expr()?;

        let is_where = matches!(self.peek(), TokenKind::Ident(w) if w == "where");
        if is_where {
            let target_var = match &rhs {
                Expr::Ident(s) => s.clone(),
                _ => return Err("expected a single target variable before 'where'".into()),
            };
            self.advance();
            let source_fn = match self.advance() {
                TokenKind::Ident(n) => n,
                t => return self.err_prev(format!("expected source function name after 'where', got {}", t)),
            };
            self.expect(&TokenKind::LParen)?;
            let mut source_args = Vec::new();
            if self.peek() != &TokenKind::RParen {
                match self.advance() {
                    TokenKind::Ident(a) => source_args.push(a),
                    t => return self.err_prev(format!("expected argument name, got {}", t)),
                }
                while self.peek() == &TokenKind::Comma {
                    self.advance();
                    match self.advance() {
                        TokenKind::Ident(a) => source_args.push(a),
                        t => return self.err_prev(format!("expected argument name, got {}", t)),
                    }
                }
            }
            self.expect(&TokenKind::RParen)?;
            self.expect(&TokenKind::Eq)?;
            let result_var = match self.advance() {
                TokenKind::Ident(n) => n,
                t => return self.err_prev(format!("expected result variable after '=', got {}", t)),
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
            doc: Doc { members, ..Doc::default() },
            public: false,
        })
    }

    fn parse_while(&mut self) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::While)?;
        let has_paren = if self.peek() == &TokenKind::LParen {
            self.advance();
            self.enter_group();
            true
        } else {
            false
        };
        let cond = self.parse_expr()?;
        if has_paren {
            self.expect(&TokenKind::RParen)?;
            self.leave_group();
        }
        self.skip_newlines();
        let body = self.parse_block()?;
        Ok(Stmt::While(cond, body))
    }

    fn parse_if_head(&mut self) -> Result<(Expr, Vec<Stmt>), Diagnostic> {
        self.expect(&TokenKind::If)?;
        let has_paren = if self.peek() == &TokenKind::LParen {
            self.advance();
            self.enter_group();
            true
        } else {
            false
        };
        let cond = self.parse_expr()?;
        if has_paren {
            self.expect(&TokenKind::RParen)?;
            self.leave_group();
        }
        self.skip_newlines();
        let then_body = self.parse_block()?;
        self.skip_newlines();
        Ok((cond, then_body))
    }

    pub(super) fn parse_if_value(&mut self) -> Result<Expr, Diagnostic> {
        let (cond, then_body) = self.parse_if_head()?;
        if self.peek() != &TokenKind::Else {
            return self.err_here("an `if` used as a value needs an `else`".to_string());
        }
        self.advance();
        self.skip_newlines();
        let else_body = match self.peek() {
            TokenKind::If => vec![Stmt::ExprStmt(self.parse_if_value()?)],
            _ => self.parse_block()?,
        };
        Ok(Expr::If(Box::new(cond), then_body, else_body))
    }

    fn parse_if(&mut self) -> Result<Stmt, Diagnostic> {
        let (cond, then_body) = self.parse_if_head()?;
        let else_body = if self.peek() == &TokenKind::Else {
            self.advance();
            self.skip_newlines();
            if self.peek() == &TokenKind::If {
                Some(vec![self.parse_if()?])
            } else {
                Some(self.parse_block()?)
            }
        } else {
            None
        };
        Ok(Stmt::IfElse(cond, then_body, else_body))
    }

    fn parse_for(&mut self) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::For)?;
        let var = match self.advance() {
            TokenKind::Ident(n) => n,
            t => return self.err_prev(format!("expected loop variable, got {}", t)),
        };
        self.expect(&TokenKind::In)?;
        let iter = self.parse_expr()?;
        self.skip_newlines();
        let body = self.parse_block()?;
        Ok(Stmt::ForLoop(var, iter, body))
    }

    fn parse_return(&mut self) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::Return)?;
        if matches!(self.peek(), TokenKind::Newline | TokenKind::Eof | TokenKind::RBrace) {
            return Ok(Stmt::Return(Expr::Bool(false)));
        }
        let expr = self.parse_expr()?;
        self.note_return();
        self.skip_newlines();
        Ok(Stmt::Return(expr))
    }

    fn names_an_enable(&self) -> bool {
        matches!(self.tokens.get(self.cursor() + 1).map(|t| &t.kind), Some(TokenKind::Ident(_)))
    }

    fn parse_enable(&mut self) -> Result<Stmt, Diagnostic> {
        let on = matches!(self.advance(), TokenKind::Ident(word) if word == "enable");
        let TokenKind::Ident(name) = self.advance() else { unreachable!() };
        self.skip_newlines();
        Ok(Stmt::Enable(name, on))
    }

    pub(crate) fn parse_use(&mut self) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::Use)?;
        let mut segments = Vec::new();
        let mut wildcard = false;
        match self.advance() {
            TokenKind::Ident(name) => segments.push(name),
            other => return self.err_prev(format!("expected module name after 'use', got {}", other)),
        }
        while self.peek() == &TokenKind::ColonColon {
            self.advance();
            match self.advance() {
                TokenKind::Ident(name) => segments.push(name),
                TokenKind::Star => { wildcard = true; break; }
                other => return self.err_prev(format!("expected name or '*' after '::', got {}", other)),
            }
        }
        let alias = match self.peek() {
            TokenKind::Ident(word) if word == "as" => {
                self.advance();
                match self.advance() {
                    TokenKind::Ident(name) => Some(name),
                    other => return self.err_prev(format!("expected a name after 'as', got {}", other)),
                }
            }
            _ => None,
        };
        self.skip_newlines();
        Ok(Stmt::Use(segments, wildcard, alias))
    }

    fn parse_trait_def(&mut self) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::Trait)?;
        let name = match self.advance() {
            TokenKind::Ident(n) => n,
            other => return self.err_prev(format!("expected trait name, got {}", other)),
        };
        self.skip_newlines();
        self.expect(&TokenKind::LBrace)?;
        self.skip_newlines();
        let mut methods = Vec::new();
        let mut members: Vec<(String, String)> = Vec::new();
        while self.peek() != &TokenKind::RBrace && self.peek() != &TokenKind::Eof {
            let doc = self.take_doc();
            if self.peek() == &TokenKind::Fn {
                self.advance();
                match self.advance() {
                    TokenKind::Ident(m) => {
                        if let Some(text) = doc {
                            members.push((m.clone(), text));
                        }
                        methods.push(m)
                    }
                    other => return self.err_prev(format!("expected method name in trait, got {}", other)),
                }
                while !matches!(self.peek(), TokenKind::Newline | TokenKind::LBrace | TokenKind::RBrace | TokenKind::Eof) {
                    self.advance();
                }
                if self.peek() == &TokenKind::LBrace {
                    let mut depth = 1;
                    self.advance();
                    while depth > 0 && self.peek() != &TokenKind::Eof {
                        match self.advance() {
                            TokenKind::LBrace => depth += 1,
                            TokenKind::RBrace => depth -= 1,
                            _ => {}
                        }
                    }
                }
            }
            self.skip_newlines();
        }
        self.expect(&TokenKind::RBrace)?;
        self.skip_newlines();
        Ok(Stmt::TraitDef { name, methods, doc: Doc { members, ..Doc::default() }, public: false })
    }

    fn parse_impl_block(&mut self) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::Impl)?;
        let first_name = match self.advance() {
            TokenKind::Ident(n) => n,
            other => return self.err_prev(format!("expected type name after 'impl', got {}", other)),
        };
        let (type_name, trait_name) = if self.peek() == &TokenKind::For {
            self.advance();
            let tn = match self.advance() {
                TokenKind::Ident(n) => n,
                other => return self.err_prev(format!("expected type name after 'for', got {}", other)),
            };
            (tn, Some(first_name))
        } else {
            (first_name, None)
        };
        self.skip_newlines();
        self.expect(&TokenKind::LBrace)?;
        self.skip_newlines();
        let mut methods = Vec::new();
        while self.peek() != &TokenKind::RBrace && self.peek() != &TokenKind::Eof {
            let doc = self.take_doc();
            if self.peek() == &TokenKind::Pub {
                methods.push(self.parse_public()?.with_doc_text(doc));
            } else if self.peek() == &TokenKind::Fn {
                methods.push(self.parse_fn_def()?.with_doc_text(doc));
            } else {
                self.skip_newlines();
                if self.peek() != &TokenKind::Fn && self.peek() != &TokenKind::RBrace {
                    self.advance();
                }
            }
        }
        self.expect(&TokenKind::RBrace)?;
        self.skip_newlines();
        Ok(Stmt::ImplBlock { type_name, trait_name, methods })
    }

    fn parse_struct_def(&mut self) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::Struct)?;
        let name = match self.advance() {
            TokenKind::Ident(n) => n,
            other => return self.err_prev(format!("expected struct name, got {}", other)),
        };
        self.skip_newlines();
        self.expect(&TokenKind::LBrace)?;
        self.skip_newlines();
        let mut fields: Vec<(String, Option<String>)> = Vec::new();
        let mut members: Vec<(String, String)> = Vec::new();
        while self.peek() != &TokenKind::RBrace && self.peek() != &TokenKind::Eof {
            let above = self.take_doc();
            if self.peek() == &TokenKind::RBrace {
                break;
            }
            let field = self.parse_typed_param()?;
            let inline = self.inline_doc_after_last();
            if let Some(text) = inline.or(above) {
                members.push((field.0.clone(), text));
            }
            fields.push(field);
            while self.peek() == &TokenKind::Comma || self.peek() == &TokenKind::Newline {
                self.advance();
            }
        }
        self.expect(&TokenKind::RBrace)?;
        self.skip_newlines();
        Ok(Stmt::StructDef { name, fields, doc: Doc { members, ..Doc::default() }, public: false })
    }

    fn parse_enum_def(&mut self) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::Enum)?;
        let name = match self.advance() {
            TokenKind::Ident(n) => n,
            other => return self.err_prev(format!("expected enum name, got {}", other)),
        };
        self.skip_newlines();
        self.expect(&TokenKind::LBrace)?;
        self.skip_newlines();
        let mut variants: Vec<String> = Vec::new();
        let mut members: Vec<(String, String)> = Vec::new();
        while self.peek() != &TokenKind::RBrace && self.peek() != &TokenKind::Eof {
            let above = self.take_doc();
            if self.peek() == &TokenKind::RBrace {
                break;
            }
            let variant = match self.advance() {
                TokenKind::Ident(v) => v,
                other => return self.err_prev(format!("expected variant name, got {}", other)),
            };
            if variants.contains(&variant) {
                return self.err_prev(format!("`{}` already names a variant of `{}`", variant, name));
            }
            let inline = self.inline_doc_after_last();
            if let Some(text) = inline.or(above) {
                members.push((variant.clone(), text));
            }
            variants.push(variant);
            while self.peek() == &TokenKind::Comma || self.peek() == &TokenKind::Newline {
                self.advance();
            }
        }
        self.expect(&TokenKind::RBrace)?;
        self.skip_newlines();
        Ok(Stmt::EnumDef { name, variants, doc: Doc { members, ..Doc::default() }, public: false })
    }

    pub(super) fn parse_fn_def(&mut self) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::Fn)?;
        let name = match self.advance() {
            TokenKind::Ident(n) => n,
            t => return self.err_prev(format!("expected function name, got {}", t)),
        };
        self.expect(&TokenKind::LParen)?;
        self.enter_group();
        let mut params: Vec<(String, Option<String>)> = Vec::new();
        let mut members: Vec<(String, String)> = Vec::new();
        if self.peek() != &TokenKind::RParen {
            loop {
                let param = self.parse_typed_param()?;
                self.note_member(&param.0, &mut members);
                params.push(param);
                if self.peek() != &TokenKind::Comma {
                    break;
                }
                self.advance();
            }
        }
        self.expect(&TokenKind::RParen)?;
        self.leave_group();
        let return_type = if self.peek() == &TokenKind::Arrow {
            self.advance();
            Some(self.parse_type_name()?)
        } else {
            None
        };
        let text = self.inline_doc_after_last();
        self.skip_newlines();
        self.body_docs.push(Default::default());
        let outer_floats = self.floats.clone();
        for (param, ty) in &params {
            self.floats.bind(param, ty.as_deref().is_some_and(super::floats::is_float_type));
        }
        let body = self.parse_block();
        self.floats = outer_floats;
        let frame = self.body_docs.pop().unwrap_or_default();
        let body = body?;
        let returns = match (frame.returns, body.last()) {
            (Some(text), _) => Some(text),
            (None, Some(Stmt::ExprStmt(_))) => self.doc_before_closing_brace(),
            (None, _) => None,
        };
        Ok(Stmt::FnDef {
            name,
            params,
            return_type,
            body,
            doc: Doc { text, members, locals: frame.locals, returns },
            public: false,
        })
    }

    fn parse_public(&mut self) -> Result<Stmt, Diagnostic> {
        self.expect(&TokenKind::Pub)?;
        let item = match self.peek() {
            TokenKind::Fn => self.parse_fn_def()?,
            TokenKind::Struct => self.parse_struct_def()?,
            TokenKind::Enum => self.parse_enum_def()?,
            TokenKind::Trait => self.parse_trait_def()?,
            other => {
                let other = other.clone();
                return self.err_prev(format!(
                    "`pub` goes before `fn`, `Struct`, `enum` or `trait`, not {other:?}"
                ));
            }
        };
        Ok(item.made_public())
    }

    fn parse_typed_param(&mut self) -> Result<(String, Option<String>), Diagnostic> {
        let name = match self.advance() {
            TokenKind::Ident(p) => p,
            t => return self.err_prev(format!("expected parameter name, got {}", t)),
        };
        let ty = if self.peek() == &TokenKind::Colon {
            self.advance();
            Some(self.parse_type_name()?)
        } else {
            None
        };
        Ok((name, ty))
    }
}
