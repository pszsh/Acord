use std::any::Any;
use std::cell::{Ref, RefCell, RefMut};
use std::collections::HashMap;
use std::marker::PhantomData;
use std::rc::Rc;

use super::ast::{Expr, Op, Stmt};
use super::parse::Parser;
use super::token::Token;
use super::tree::Tree;
use super::value::{type_name, Value};
use super::Interpreter;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayFormat {
    Inline,
    Table,
    Tree,
}

pub type Function = Rc<dyn Fn(&mut Interpreter, &[Value], u32) -> Result<Value, String>>;
pub type Form = Rc<dyn Fn(&mut Interpreter, &[Expr], u32) -> Result<Value, String>>;

#[derive(Clone)]
pub(crate) enum Callable {
    Values(Function),
    Form(Form),
}

#[derive(Clone)]
pub(crate) struct Registered {
    pub(crate) owner: Rc<str>,
    pub(crate) callable: Callable,
}

pub trait Syntax {
    fn rewrite(&self, _tokens: &mut Vec<Token>) {}
    fn rewrite_compiled(&self, tokens: &mut Vec<Token>) {
        self.rewrite(tokens)
    }
    fn statement(&self, _parser: &mut Parser) -> Option<Result<Stmt, String>> {
        None
    }
    fn classify_line(&self, _trimmed: &str) -> Option<bool> {
        None
    }
    fn binding_name(&self, _trimmed: &str) -> Option<String> {
        None
    }
}

pub trait Names {
    fn ident(&self, _interp: &Interpreter, _name: &str) -> Option<Result<Value, String>> {
        None
    }
    fn qualified(&self, _interp: &Interpreter, _base: &str, _segment: &str) -> Option<Result<Value, String>> {
        None
    }
    fn path(&self, _interp: &Interpreter, _segments: &[&str]) -> Option<Result<Value, String>> {
        None
    }
    fn call_path(&self, _interp: &mut Interpreter, _segments: &[&str], _args: &[Value], _depth: u32) -> Option<Result<Value, String>> {
        None
    }
}

pub trait FromValue: Sized {
    fn from_value(value: &Value) -> Result<Self, String>;
}

pub trait IntoValue {
    fn into_value(self) -> Value;
}

pub trait IntoResult {
    fn into_result(self) -> Result<Value, String>;
}

impl<T: IntoValue> IntoResult for T {
    fn into_result(self) -> Result<Value, String> {
        Ok(self.into_value())
    }
}

impl<T: IntoValue> IntoResult for Result<T, String> {
    fn into_result(self) -> Result<Value, String> {
        self.map(IntoValue::into_value)
    }
}

fn expected(what: &str, value: &Value) -> String {
    format!("expected {what}, got {}", type_name(value))
}

impl FromValue for Value {
    fn from_value(value: &Value) -> Result<Self, String> {
        Ok(value.clone())
    }
}

impl FromValue for f64 {
    fn from_value(value: &Value) -> Result<Self, String> {
        value.as_f64().ok_or_else(|| expected("a number", value))
    }
}

impl FromValue for bool {
    fn from_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Bool(b) => Ok(*b),
            other => Err(expected("a bool", other)),
        }
    }
}

impl FromValue for String {
    fn from_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Str(s) => Ok(s.clone()),
            other => Err(expected("a string", other)),
        }
    }
}

impl FromValue for Object {
    fn from_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Object(object) => Ok(object.clone()),
            other => Err(expected("an object", other)),
        }
    }
}

impl<T: FromValue> FromValue for Vec<T> {
    fn from_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Array(items) => items.iter().map(T::from_value).collect(),
            other => Err(expected("an array", other)),
        }
    }
}

impl IntoValue for Value {
    fn into_value(self) -> Value {
        self
    }
}

impl IntoValue for f64 {
    fn into_value(self) -> Value {
        Value::Number(self)
    }
}

impl IntoValue for bool {
    fn into_value(self) -> Value {
        Value::Bool(self)
    }
}

impl IntoValue for String {
    fn into_value(self) -> Value {
        Value::Str(self)
    }
}

impl IntoValue for &str {
    fn into_value(self) -> Value {
        Value::Str(self.to_owned())
    }
}

impl IntoValue for () {
    fn into_value(self) -> Value {
        Value::Void
    }
}

impl IntoValue for Object {
    fn into_value(self) -> Value {
        Value::Object(self)
    }
}

impl<T: IntoValue> IntoValue for Vec<T> {
    fn into_value(self) -> Value {
        Value::Array(self.into_iter().map(IntoValue::into_value).collect())
    }
}

pub trait Native<Args> {
    fn native(self, name: &str) -> Function;
}

macro_rules! native {
    ($($arg:ident),*) => {
        impl<F, R, $($arg),*> Native<($($arg,)*)> for F
        where
            F: Fn($($arg),*) -> R + 'static,
            R: IntoResult,
            $($arg: FromValue,)*
        {
            #[allow(non_snake_case)]
            fn native(self, name: &str) -> Function {
                let name: Rc<str> = name.into();
                Rc::new(move |_interp: &mut Interpreter, args: &[Value], _depth: u32| {
                    let [$($arg),*] = args else {
                        let named: &[&str] = &[$(stringify!($arg)),*];
                        let wanted = named.len();
                        return Err(format!("{name}() expects {wanted} argument{}, got {}", if wanted == 1 { "" } else { "s" }, args.len()));
                    };
                    $(let $arg = $arg::from_value($arg).map_err(|e| format!("{name}(): {e}"))?;)*
                    (self)($($arg),*).into_result()
                })
            }
        }
    };
}

native!();
native!(A);
native!(A, B);
native!(A, B, C);
native!(A, B, C, D);
native!(A, B, C, D, E);
native!(A, B, C, D, E, G);

type Getter = Rc<dyn Fn(&Object) -> Value>;
type Setter = Rc<dyn Fn(&Object, Value) -> Result<(), String>>;
type Method = Rc<dyn Fn(&mut Interpreter, &Object, &[Value], u32) -> Result<Value, String>>;
type AnyField = Rc<dyn Fn(&Object, &str) -> Option<Value>>;
type AnySet = Rc<dyn Fn(&Object, &str, Value) -> Option<Result<(), String>>>;
type AnyMethod = Rc<dyn Fn(&mut Interpreter, &Object, &str, &[Value], u32) -> Option<Result<Value, String>>>;
type Operator = Rc<dyn Fn(&mut Interpreter, Op, &Value, &Value, u32) -> Option<Result<Value, String>>>;
type Shown = Rc<dyn Fn(&Object, DisplayFormat) -> Value>;
type Shaped = Rc<dyn Fn(&Object) -> Tree>;
type Copied = Rc<dyn Fn(&Object) -> Value>;
type Equal = Rc<dyn Fn(&Object, &Object) -> bool>;
type Unary = Rc<dyn Fn(&mut Interpreter, Op, &Object, u32) -> Option<Result<Value, String>>>;

pub struct ObjectKind {
    name: String,
    fields: HashMap<String, (Getter, Option<Setter>)>,
    methods: HashMap<String, Method>,
    any_field: Option<AnyField>,
    any_set: Option<AnySet>,
    any_method: Option<AnyMethod>,
    display: Option<Shown>,
    tree: Option<Shaped>,
    copy: Option<Copied>,
    equal: Option<Equal>,
    operator: Option<Operator>,
    unary: Option<Unary>,
    acts: &'static [&'static str],
}

impl ObjectKind {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn acts(&self) -> &'static [&'static str] {
        self.acts
    }
}

#[derive(Clone)]
pub struct Object {
    kind: Rc<ObjectKind>,
    data: Rc<dyn Any>,
}

impl std::fmt::Debug for Object {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<{}>", self.kind.name)
    }
}

impl Object {
    pub fn kind(&self) -> &ObjectKind {
        &self.kind
    }

    pub fn name(&self) -> &str {
        &self.kind.name
    }

    pub fn is<T: 'static>(&self) -> bool {
        self.data.is::<RefCell<T>>()
    }

    pub fn borrow<T: 'static>(&self) -> Option<Ref<'_, T>> {
        self.data.downcast_ref::<RefCell<T>>().map(RefCell::borrow)
    }

    pub fn borrow_mut<T: 'static>(&self) -> Option<RefMut<'_, T>> {
        self.data.downcast_ref::<RefCell<T>>().map(RefCell::borrow_mut)
    }

    pub fn same(&self, other: &Object) -> bool {
        Rc::ptr_eq(&self.data, &other.data)
    }

    pub(crate) fn field(&self, name: &str) -> Option<Value> {
        match self.kind.fields.get(name) {
            Some((get, _)) => Some(get(self)),
            None => self.kind.any_field.as_ref().and_then(|any| any(self, name)),
        }
    }

    pub(crate) fn set_field(&self, name: &str, value: Value) -> Option<Result<(), String>> {
        match self.kind.fields.get(name) {
            Some((_, Some(set))) => Some(set(self, value)),
            Some((_, None)) => Some(Err(format!("the field '{name}' of {} cannot be set", self.kind.name))),
            None => self.kind.any_set.as_ref().and_then(|any| any(self, name, value)),
        }
    }

    pub(crate) fn call(&self, interp: &mut Interpreter, method: &str, args: &[Value], depth: u32) -> Option<Result<Value, String>> {
        match self.kind.methods.get(method).cloned() {
            Some(method) => Some(method(interp, self, args, depth)),
            None => self.kind.any_method.clone().and_then(|any| any(interp, self, method, args, depth)),
        }
    }

    pub(crate) fn displayed(&self, format: DisplayFormat) -> Option<Value> {
        self.kind.display.as_ref().map(|display| display(self, format))
    }

    pub(crate) fn tree(&self) -> Option<Tree> {
        self.kind.tree.as_ref().map(|tree| tree(self))
    }

    pub(crate) fn copied(&self) -> Value {
        match &self.kind.copy {
            Some(copy) => copy(self),
            None => Value::Object(self.clone()),
        }
    }

    pub(crate) fn equal(&self, other: &Object) -> bool {
        match &self.kind.equal {
            Some(equal) if Rc::ptr_eq(&self.kind, &other.kind) => equal(self, other),
            _ => self.same(other),
        }
    }

    pub(crate) fn operator(&self) -> Option<Operator> {
        self.kind.operator.clone()
    }

    pub(crate) fn unary(&self, interp: &mut Interpreter, op: Op, depth: u32) -> Option<Result<Value, String>> {
        let unary = self.kind.unary.clone()?;
        unary(interp, op, self, depth)
    }
}

pub struct Kind<T> {
    kind: Rc<ObjectKind>,
    held: PhantomData<fn() -> T>,
}

impl<T> Clone for Kind<T> {
    fn clone(&self) -> Self {
        Kind { kind: self.kind.clone(), held: PhantomData }
    }
}

impl<T: 'static> Kind<T> {
    pub fn of(object: &Object) -> Option<Kind<T>> {
        object.is::<T>().then(|| Kind { kind: object.kind.clone(), held: PhantomData })
    }

    pub fn make(&self, value: T) -> Value {
        Value::Object(self.object(value))
    }

    pub fn object(&self, value: T) -> Object {
        Object { kind: self.kind.clone(), data: Rc::new(RefCell::new(value)) }
    }

    pub fn name(&self) -> &str {
        &self.kind.name
    }
}

pub struct KindBuilder<T> {
    kind: ObjectKind,
    held: PhantomData<fn() -> T>,
}

fn held<T: 'static>(object: &Object) -> Ref<'_, T> {
    object.borrow::<T>().expect("an object's kind is built for the type it holds")
}

fn held_mut<T: 'static>(object: &Object) -> RefMut<'_, T> {
    object.borrow_mut::<T>().expect("an object's kind is built for the type it holds")
}

impl<T: 'static> KindBuilder<T> {
    pub fn new(name: &str) -> KindBuilder<T> {
        KindBuilder {
            kind: ObjectKind {
                name: name.to_owned(),
                fields: HashMap::new(),
                methods: HashMap::new(),
                any_field: None,
                any_set: None,
                any_method: None,
                display: None,
                tree: None,
                copy: None,
                equal: None,
                operator: None,
                unary: None,
                acts: &[],
            },
            held: PhantomData,
        }
    }

    pub fn field<V: IntoValue>(mut self, name: &str, get: impl Fn(&T) -> V + 'static) -> Self {
        let get: Getter = Rc::new(move |object| get(&held::<T>(object)).into_value());
        self.kind.fields.insert(name.to_owned(), (get, None));
        self
    }

    pub fn field_mut<V: IntoValue, W: FromValue>(
        mut self,
        name: &str,
        get: impl Fn(&T) -> V + 'static,
        set: impl Fn(&mut T, W) -> Result<(), String> + 'static,
    ) -> Self {
        let field = name.to_owned();
        let get: Getter = Rc::new(move |object| get(&held::<T>(object)).into_value());
        let set: Setter = Rc::new(move |object, value| {
            let value = W::from_value(&value).map_err(|e| format!("{field}: {e}"))?;
            set(&mut held_mut::<T>(object), value)
        });
        self.kind.fields.insert(name.to_owned(), (get, Some(set)));
        self
    }

    pub fn method(mut self, name: &str, method: impl Fn(&mut Interpreter, &Object, &[Value], u32) -> Result<Value, String> + 'static) -> Self {
        self.kind.methods.insert(name.to_owned(), Rc::new(method));
        self
    }

    pub fn any_field(mut self, field: impl Fn(&Object, &str) -> Option<Value> + 'static) -> Self {
        self.kind.any_field = Some(Rc::new(field));
        self
    }

    pub fn any_set(mut self, set: impl Fn(&Object, &str, Value) -> Option<Result<(), String>> + 'static) -> Self {
        self.kind.any_set = Some(Rc::new(set));
        self
    }

    pub fn any_method(mut self, method: impl Fn(&mut Interpreter, &Object, &str, &[Value], u32) -> Option<Result<Value, String>> + 'static) -> Self {
        self.kind.any_method = Some(Rc::new(method));
        self
    }

    pub fn display(mut self, display: impl Fn(&T, DisplayFormat) -> Value + 'static) -> Self {
        self.kind.display = Some(Rc::new(move |object, format| display(&held::<T>(object), format)));
        self
    }

    pub fn tree(mut self, tree: impl Fn(&T) -> Tree + 'static) -> Self {
        self.kind.tree = Some(Rc::new(move |object| tree(&held::<T>(object))));
        self
    }

    pub fn copy(mut self, copy: impl Fn(&Object) -> Value + 'static) -> Self {
        self.kind.copy = Some(Rc::new(copy));
        self
    }

    pub fn equal(mut self, equal: impl Fn(&T, &T) -> bool + 'static) -> Self {
        self.kind.equal = Some(Rc::new(move |a, b| equal(&held::<T>(a), &held::<T>(b))));
        self
    }

    pub fn operator(mut self, operator: impl Fn(&mut Interpreter, Op, &Value, &Value, u32) -> Option<Result<Value, String>> + 'static) -> Self {
        self.kind.operator = Some(Rc::new(operator));
        self
    }

    pub fn unary(mut self, unary: impl Fn(&mut Interpreter, Op, &Object, u32) -> Option<Result<Value, String>> + 'static) -> Self {
        self.kind.unary = Some(Rc::new(unary));
        self
    }

    pub fn acts(mut self, acts: &'static [&'static str]) -> Self {
        self.kind.acts = acts;
        self
    }

    pub fn build(self) -> Kind<T> {
        Kind { kind: Rc::new(self.kind), held: PhantomData }
    }
}

pub struct Extension {
    pub(crate) name: Rc<str>,
    pub(crate) functions: Vec<(String, Callable)>,
    pub(crate) syntax: Option<Rc<dyn Syntax>>,
    pub(crate) names: Option<Rc<dyn Names>>,
    pub(crate) docs: Vec<(String, String)>,
}

impl Extension {
    pub fn new(name: &str) -> Extension {
        Extension { name: name.into(), functions: Vec::new(), syntax: None, names: None, docs: Vec::new() }
    }

    pub fn function<Args>(mut self, name: &str, function: impl Native<Args>) -> Self {
        let native = function.native(name);
        self.functions.push((name.to_owned(), Callable::Values(native)));
        self
    }

    pub fn values(mut self, name: &str, function: impl Fn(&mut Interpreter, &[Value], u32) -> Result<Value, String> + 'static) -> Self {
        self.functions.push((name.to_owned(), Callable::Values(Rc::new(function))));
        self
    }

    pub fn form(mut self, name: &str, form: impl Fn(&mut Interpreter, &[Expr], u32) -> Result<Value, String> + 'static) -> Self {
        self.functions.push((name.to_owned(), Callable::Form(Rc::new(form))));
        self
    }

    pub fn syntax(mut self, syntax: impl Syntax + 'static) -> Self {
        self.syntax = Some(Rc::new(syntax));
        self
    }

    pub fn names(mut self, names: impl Names + 'static) -> Self {
        self.names = Some(Rc::new(names));
        self
    }

    pub fn doc(mut self, term: &str, text: &str) -> Self {
        self.docs.push((term.to_owned(), text.to_owned()));
        self
    }
}

#[derive(Clone)]
pub(crate) struct Grammar {
    pub(crate) owner: Rc<str>,
    pub(crate) syntax: Rc<dyn Syntax>,
}

#[derive(Clone, Default)]
pub(crate) struct Extended {
    pub(crate) names_in_order: Vec<Rc<str>>,
    pub(crate) functions: HashMap<String, Registered>,
    pub(crate) syntax: Vec<Grammar>,
    pub(crate) names: Vec<Rc<dyn Names>>,
    pub(crate) docs: HashMap<String, Vec<String>>,
}

impl Extended {
    pub(crate) fn add(&mut self, extension: Extension, is_builtin: impl Fn(&str) -> bool) -> Result<(), String> {
        if self.names_in_order.contains(&extension.name) {
            return Err(format!("the extension '{}' is already added", extension.name));
        }
        let mut named = std::collections::HashSet::new();
        for (name, _) in &extension.functions {
            if !named.insert(name.as_str()) {
                return Err(format!("the extension '{}' names '{name}' twice", extension.name));
            }
            if is_builtin(name) {
                return Err(format!("the extension '{}' names '{name}', which is a builtin", extension.name));
            }
            if let Some(held) = self.functions.get(name) {
                return Err(format!("the extension '{}' names '{name}', which '{}' already does", extension.name, held.owner));
            }
        }
        for (name, callable) in extension.functions {
            self.functions.insert(name, Registered { owner: extension.name.clone(), callable });
        }
        self.syntax.extend(extension.syntax.map(|syntax| Grammar { owner: extension.name.clone(), syntax }));
        self.names.extend(extension.names);
        for (term, text) in extension.docs {
            self.docs.entry(term).or_default().push(text);
        }
        self.names_in_order.push(extension.name);
        Ok(())
    }
}
