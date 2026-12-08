//! Expression engine for virtual (derived) tags (unit 11).
//!
//! A small hand-written Pratt/recursive-descent parser turns an expression such as
//! `if(pv_power > 50, 100 * ac_power / pv_power, 0)` into an AST once; the AST is then evaluated
//! every poll against a lookup of tag values by key.
//!
//! Grammar (lowest to highest precedence):
//! `||`, `&&`, `== !=`, `< <= > >=`, `+ -`, `* / %`, unary `- + !`, `^` (right-associative, so
//! `2^3^2 = 2^9` and `-2^2 = -4`). Booleans are numbers: comparisons give 1 or 0 and anything
//! non-zero is true. `&&`, `||` and `if(cond, a, b)` short-circuit, so a branch that is not taken
//! may divide by zero or reference a missing tag without failing the whole expression.
//!
//! Identifiers are tag keys (`[A-Za-z_][A-Za-z0-9_]*`); `pi` and `e` are constants. Functions are
//! listed in [`FUNCTIONS`]. The stateful functions `integral(x)`, `delta(x)`, `prev(x)` and
//! `avg_today(x)` need
//! history between evaluations: their arguments are collected into numbered *slots* at parse time
//! (see [`Expr::slots`]) and the caller supplies each slot's output (see [`Expr::eval_slots`] and
//! [`SlotState`]). [`Expr::eval`] rejects them with [`EvalError::Stateful`].
use std::fmt;

/// Stateful functions, resolved by the caller between evaluations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateFn {
    /// Trapezoidal time integral of a power in W, in kWh.
    Integral,
    /// Change of the argument since the previous evaluation.
    Delta,
    /// The argument's value at the previous evaluation.
    Prev,
    /// Time-weighted average of the argument since local midnight.
    DayAvg,
}

impl StateFn {
    pub fn name(self) -> &'static str {
        match self {
            StateFn::Integral => "integral",
            StateFn::Delta => "delta",
            StateFn::Prev => "prev",
            StateFn::DayAvg => "avg_today",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "integral" => StateFn::Integral,
            "delta" => StateFn::Delta,
            "prev" => StateFn::Prev,
            "avg_today" => StateFn::DayAvg,
            _ => return None,
        })
    }
}

/// Built-in pure functions: (name, min args, max args (None = unbounded), description).
pub const FUNCTIONS: &[(&str, usize, Option<usize>, &str)] = &[
    (
        "if",
        3,
        Some(3),
        "if(cond, a, b): a when cond is non-zero, else b",
    ),
    ("abs", 1, Some(1), "absolute value"),
    ("sqrt", 1, Some(1), "square root"),
    ("cbrt", 1, Some(1), "cube root"),
    ("exp", 1, Some(1), "e^x"),
    ("ln", 1, Some(1), "natural logarithm"),
    ("log10", 1, Some(1), "base-10 logarithm"),
    ("log", 1, Some(2), "log(x, base); log(x) is base 10"),
    ("pow", 2, Some(2), "pow(x, y) = x^y"),
    ("min", 1, None, "smallest argument"),
    ("max", 1, None, "largest argument"),
    ("sum", 1, None, "sum of arguments"),
    ("avg", 1, None, "mean of arguments"),
    ("clamp", 3, Some(3), "clamp(x, lo, hi)"),
    ("round", 1, Some(2), "round(x[, decimals])"),
    ("floor", 1, Some(1), "round down"),
    ("ceil", 1, Some(1), "round up"),
    ("sin", 1, Some(1), "sine (radians)"),
    ("cos", 1, Some(1), "cosine (radians)"),
    ("tan", 1, Some(1), "tangent (radians)"),
    ("asin", 1, Some(1), "arc sine"),
    ("acos", 1, Some(1), "arc cosine"),
    ("atan", 1, Some(1), "arc tangent"),
    ("atan2", 2, Some(2), "atan2(y, x)"),
    ("sinh", 1, Some(1), "hyperbolic sine"),
    ("cosh", 1, Some(1), "hyperbolic cosine"),
    ("tanh", 1, Some(1), "hyperbolic tangent"),
    ("hypot", 2, Some(2), "hypot(x, y) = sqrt(x^2 + y^2)"),
    ("sign", 1, Some(1), "-1, 0 or 1"),
    ("deg", 1, Some(1), "radians to degrees"),
    ("rad", 1, Some(1), "degrees to radians"),
    (
        "integral",
        1,
        Some(1),
        "stateful: time integral of a W value, in kWh",
    ),
    (
        "delta",
        1,
        Some(1),
        "stateful: change since the previous poll",
    ),
    ("prev", 1, Some(1), "stateful: value at the previous poll"),
    (
        "avg_today",
        1,
        Some(1),
        "stateful: time-weighted average since local midnight",
    ),
];

/// Names that are not tag keys (constants).
pub const CONSTANTS: &[&str] = &["pi", "e"];

/// True if `name` is a constant or function name (not usable as a virtual-tag key).
pub fn is_reserved(name: &str) -> bool {
    CONSTANTS.contains(&name) || FUNCTIONS.iter().any(|f| f.0 == name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

/// AST node.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Num(f64),
    /// Tag reference: key and character position in the source.
    Ref(String, usize),
    Unary(UnOp, Box<Node>),
    Binary(BinOp, Box<Node>, Box<Node>),
    /// Built-in pure function (name from [`FUNCTIONS`]).
    Call(&'static str, Vec<Node>),
    /// Output of stateful slot `n` (see [`Expr::slots`]).
    Slot(usize),
}

/// A stateful call site: the function and its (stateless) argument.
#[derive(Debug, Clone, PartialEq)]
pub struct Slot {
    pub func: StateFn,
    pub arg: Node,
}

/// A parsed expression.
#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub root: Node,
    /// Stateful call sites in source order; `Node::Slot(i)` refers to `slots[i]`.
    pub slots: Vec<Slot>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParseError {
    /// Character (not byte) offset into the source.
    pub position: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at position {}", self.message, self.position)
    }
}
impl std::error::Error for ParseError {}

#[derive(Debug, Clone, PartialEq)]
pub enum EvalError {
    /// A referenced tag has no value.
    Missing(String),
    /// The result (or a stateful slot) is NaN or infinite.
    NonFinite,
    /// A stateful function was used where only stateless evaluation is possible.
    Stateful(&'static str),
    /// A stateful slot has no output yet (e.g. `delta` on the first poll).
    NoState(&'static str),
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EvalError::Missing(k) => write!(f, "no value for {k}"),
            EvalError::NonFinite => write!(f, "result is not a finite number"),
            EvalError::Stateful(n) => write!(f, "{n}() is n/a in preview"),
            EvalError::NoState(n) => write!(f, "{n}() has no previous value yet"),
        }
    }
}
impl std::error::Error for EvalError {}

// ---------------------------------------------------------------------------------------------
// Lexer

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Op(&'static str),
    LParen,
    RParen,
    Comma,
    End,
}

const OPS: &[&str] = &[
    "<=", ">=", "==", "!=", "&&", "||", "+", "-", "*", "/", "%", "^", "<", ">", "!",
];

fn lex(src: &str) -> Result<Vec<(usize, Tok)>, ParseError> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let err = |pos: usize, m: String| ParseError {
        position: pos,
        message: m,
    };
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            // Exponent: 1e3, 2.5E-4 (only when followed by digits, so `2e` is an error below).
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                    j += 1;
                }
                if j < chars.len() && chars[j].is_ascii_digit() {
                    i = j;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let s: String = chars[start..i].iter().collect();
            let v: f64 = s
                .parse()
                .map_err(|_| err(start, format!("invalid number '{s}'")))?;
            if i < chars.len() && (chars[i].is_ascii_alphabetic() || chars[i] == '_') {
                return Err(err(i, "unexpected character after number".into()));
            }
            out.push((start, Tok::Num(v)));
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push((start, Tok::Ident(chars[start..i].iter().collect())));
            continue;
        }
        match c {
            '(' => out.push((i, Tok::LParen)),
            ')' => out.push((i, Tok::RParen)),
            ',' => out.push((i, Tok::Comma)),
            _ => {
                let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
                if let Some(op) = OPS.iter().find(|o| o.len() == 2 && **o == two) {
                    out.push((i, Tok::Op(op)));
                    i += 2;
                    continue;
                }
                let one = c.to_string();
                match OPS.iter().find(|o| o.len() == 1 && **o == one) {
                    Some(op) => out.push((i, Tok::Op(op))),
                    None => {
                        let hint = match c {
                            '&' => " (use &&)",
                            '|' => " (use ||)",
                            '=' => " (use == to compare)",
                            '[' | ']' => " (reference tags by key, e.g. pv_power)",
                            _ => "",
                        };
                        return Err(err(i, format!("unexpected character '{c}'{hint}")));
                    }
                }
            }
        }
        i += 1;
    }
    out.push((chars.len(), Tok::End));
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// Parser

struct Parser {
    toks: Vec<(usize, Tok)>,
    i: usize,
    slots: Vec<Slot>,
    /// Depth of stateful-call arguments being parsed (nesting is not allowed).
    in_slot: bool,
    depth: usize,
}

const MAX_DEPTH: usize = 200;

fn bin_prec(op: &str) -> Option<(u8, BinOp)> {
    Some(match op {
        "||" => (1, BinOp::Or),
        "&&" => (2, BinOp::And),
        "==" => (3, BinOp::Eq),
        "!=" => (3, BinOp::Ne),
        "<" => (4, BinOp::Lt),
        "<=" => (4, BinOp::Le),
        ">" => (4, BinOp::Gt),
        ">=" => (4, BinOp::Ge),
        "+" => (5, BinOp::Add),
        "-" => (5, BinOp::Sub),
        "*" => (6, BinOp::Mul),
        "/" => (6, BinOp::Div),
        "%" => (6, BinOp::Rem),
        _ => return None,
    })
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.i].1
    }
    fn pos(&self) -> usize {
        self.toks[self.i].0
    }
    fn next(&mut self) -> (usize, Tok) {
        let t = self.toks[self.i].clone();
        if self.i + 1 < self.toks.len() {
            self.i += 1;
        }
        t
    }
    fn err<T>(&self, pos: usize, m: impl Into<String>) -> Result<T, ParseError> {
        Err(ParseError {
            position: pos,
            message: m.into(),
        })
    }
    fn unexpected<T>(&self) -> Result<T, ParseError> {
        let m = match self.peek() {
            Tok::End => "unexpected end of expression".to_string(),
            Tok::Num(n) => format!("unexpected number {n}"),
            Tok::Ident(s) => format!("unexpected name '{s}'"),
            Tok::Op(o) => format!("unexpected operator '{o}'"),
            Tok::LParen => "unexpected '('".to_string(),
            Tok::RParen => "unexpected ')'".to_string(),
            Tok::Comma => "unexpected ','".to_string(),
        };
        self.err(self.pos(), m)
    }

    /// Binary operators with precedence climbing (all left-associative).
    fn binary(&mut self, min_prec: u8) -> Result<Node, ParseError> {
        let mut lhs = self.unary()?;
        while let Tok::Op(op) = *self.peek() {
            let Some((prec, bop)) = bin_prec(op) else {
                break;
            };
            if prec < min_prec {
                break;
            }
            self.next();
            let rhs = self.binary(prec + 1)?;
            lhs = Node::Binary(bop, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> Result<Node, ParseError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.err(self.pos(), "expression nested too deeply");
        }
        let r = match *self.peek() {
            Tok::Op("-") => {
                self.next();
                Ok(Node::Unary(UnOp::Neg, Box::new(self.unary()?)))
            }
            Tok::Op("+") => {
                self.next();
                self.unary()
            }
            Tok::Op("!") => {
                self.next();
                Ok(Node::Unary(UnOp::Not, Box::new(self.unary()?)))
            }
            _ => self.power(),
        };
        self.depth -= 1;
        r
    }

    /// `^` binds tighter than unary minus on its left and is right-associative.
    fn power(&mut self) -> Result<Node, ParseError> {
        let base = self.primary()?;
        if *self.peek() == Tok::Op("^") {
            self.next();
            let exp = self.unary()?;
            return Ok(Node::Binary(BinOp::Pow, Box::new(base), Box::new(exp)));
        }
        Ok(base)
    }

    fn primary(&mut self) -> Result<Node, ParseError> {
        let pos = self.pos();
        match self.peek().clone() {
            Tok::Num(v) => {
                self.next();
                Ok(Node::Num(v))
            }
            Tok::LParen => {
                self.next();
                let e = self.binary(0)?;
                self.expect_rparen(pos)?;
                Ok(e)
            }
            Tok::Ident(name) => {
                self.next();
                if *self.peek() == Tok::LParen {
                    self.next();
                    return self.call(name, pos);
                }
                match name.as_str() {
                    "pi" => Ok(Node::Num(std::f64::consts::PI)),
                    "e" => Ok(Node::Num(std::f64::consts::E)),
                    _ => Ok(Node::Ref(name, pos)),
                }
            }
            _ => self.unexpected(),
        }
    }

    fn expect_rparen(&mut self, open: usize) -> Result<(), ParseError> {
        match self.peek() {
            Tok::RParen => {
                self.next();
                Ok(())
            }
            Tok::End => self.err(open, "unclosed '('"),
            _ => self.unexpected(),
        }
    }

    fn call(&mut self, name: String, pos: usize) -> Result<Node, ParseError> {
        let Some(&(fname, min, max, _)) = FUNCTIONS.iter().find(|f| f.0 == name) else {
            return self.err(pos, format!("unknown function '{name}'"));
        };
        let stateful = StateFn::parse(fname);
        if stateful.is_some() && self.in_slot {
            return self.err(
                pos,
                format!("{fname}() cannot be nested in another stateful function"),
            );
        }
        let was = self.in_slot;
        self.in_slot = was || stateful.is_some();
        let mut args = Vec::new();
        if *self.peek() != Tok::RParen {
            loop {
                args.push(self.binary(0)?);
                match self.peek() {
                    Tok::Comma => {
                        self.next();
                    }
                    _ => break,
                }
            }
        }
        self.in_slot = was;
        self.expect_rparen(pos + name.chars().count())?;
        let n = args.len();
        if n < min || max.is_some_and(|m| n > m) {
            let want = match max {
                Some(m) if m == min => format!("{min}"),
                Some(m) => format!("{min} to {m}"),
                None => format!("at least {min}"),
            };
            return self.err(pos, format!("{fname}() takes {want} argument(s), got {n}"));
        }
        if let Some(func) = stateful {
            let arg = args.pop().expect("arity checked");
            self.slots.push(Slot { func, arg });
            return Ok(Node::Slot(self.slots.len() - 1));
        }
        Ok(Node::Call(fname, args))
    }
}

// ---------------------------------------------------------------------------------------------
// Evaluation

fn truthy(v: f64) -> bool {
    v != 0.0 && !v.is_nan()
}
fn b(v: bool) -> f64 {
    if v {
        1.0
    } else {
        0.0
    }
}

type Lookup<'a> = &'a dyn Fn(&str) -> Option<f64>;

struct Env<'a> {
    vars: Lookup<'a>,
    /// None = stateless evaluation (slots are an error).
    slots: Option<&'a [Option<f64>]>,
    expr: &'a Expr,
}

impl Env<'_> {
    fn eval(&self, n: &Node) -> Result<f64, EvalError> {
        Ok(match n {
            Node::Num(v) => *v,
            Node::Ref(k, _) => (self.vars)(k).ok_or_else(|| EvalError::Missing(k.clone()))?,
            Node::Slot(i) => {
                let name = self.expr.slots[*i].func.name();
                match self.slots {
                    None => return Err(EvalError::Stateful(name)),
                    Some(s) => s
                        .get(*i)
                        .copied()
                        .flatten()
                        .ok_or(EvalError::NoState(name))?,
                }
            }
            Node::Unary(op, a) => {
                let a = self.eval(a)?;
                match op {
                    UnOp::Neg => -a,
                    UnOp::Not => b(!truthy(a)),
                }
            }
            Node::Binary(BinOp::And, l, r) => b(truthy(self.eval(l)?) && truthy(self.eval(r)?)),
            Node::Binary(BinOp::Or, l, r) => b(truthy(self.eval(l)?) || truthy(self.eval(r)?)),
            Node::Binary(op, l, r) => {
                let (l, r) = (self.eval(l)?, self.eval(r)?);
                match op {
                    BinOp::Add => l + r,
                    BinOp::Sub => l - r,
                    BinOp::Mul => l * r,
                    BinOp::Div => l / r,
                    BinOp::Rem => l % r,
                    BinOp::Pow => l.powf(r),
                    BinOp::Lt => b(l < r),
                    BinOp::Le => b(l <= r),
                    BinOp::Gt => b(l > r),
                    BinOp::Ge => b(l >= r),
                    BinOp::Eq => b(l == r),
                    BinOp::Ne => b(l != r),
                    BinOp::And | BinOp::Or => unreachable!("handled above"),
                }
            }
            Node::Call("if", a) => {
                if truthy(self.eval(&a[0])?) {
                    self.eval(&a[1])?
                } else {
                    self.eval(&a[2])?
                }
            }
            Node::Call(f, a) => {
                let v: Vec<f64> = a.iter().map(|x| self.eval(x)).collect::<Result<_, _>>()?;
                call(f, &v)
            }
        })
    }
}

fn call(f: &str, v: &[f64]) -> f64 {
    let x = v[0];
    match f {
        "abs" => x.abs(),
        "sqrt" => x.sqrt(),
        "cbrt" => x.cbrt(),
        "exp" => x.exp(),
        "ln" => x.ln(),
        "log10" => x.log10(),
        "log" => match v.get(1) {
            Some(base) => x.ln() / base.ln(),
            None => x.log10(),
        },
        "pow" => x.powf(v[1]),
        "min" => v.iter().copied().fold(f64::INFINITY, f64::min),
        "max" => v.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        "sum" => v.iter().sum(),
        "avg" => v.iter().sum::<f64>() / v.len() as f64,
        "clamp" => {
            let (lo, hi) = (v[1], v[2]);
            if lo > hi {
                f64::NAN
            } else {
                x.clamp(lo, hi)
            }
        }
        "round" => match v.get(1) {
            Some(d) => {
                let m = 10f64.powi(d.round().clamp(-15.0, 15.0) as i32);
                (x * m).round() / m
            }
            None => x.round(),
        },
        "floor" => x.floor(),
        "ceil" => x.ceil(),
        "sin" => x.sin(),
        "cos" => x.cos(),
        "tan" => x.tan(),
        "asin" => x.asin(),
        "acos" => x.acos(),
        "atan" => x.atan(),
        "atan2" => x.atan2(v[1]),
        "sinh" => x.sinh(),
        "cosh" => x.cosh(),
        "tanh" => x.tanh(),
        "hypot" => x.hypot(v[1]),
        "sign" => {
            if x > 0.0 {
                1.0
            } else if x < 0.0 {
                -1.0
            } else {
                0.0
            }
        }
        "deg" => x.to_degrees(),
        "rad" => x.to_radians(),
        _ => unreachable!("unknown function {f} passed the parser"),
    }
}

fn collect_refs(n: &Node, out: &mut Vec<(String, usize)>) {
    match n {
        Node::Ref(k, p) => out.push((k.clone(), *p)),
        Node::Unary(_, a) => collect_refs(a, out),
        Node::Binary(_, l, r) => {
            collect_refs(l, out);
            collect_refs(r, out);
        }
        Node::Call(_, a) => a.iter().for_each(|x| collect_refs(x, out)),
        Node::Num(_) | Node::Slot(_) => {}
    }
}

impl Expr {
    /// Parse an expression. Errors carry the character position of the problem.
    pub fn parse(src: &str) -> Result<Expr, ParseError> {
        let toks = lex(src)?;
        if toks.len() == 1 {
            return Err(ParseError {
                position: 0,
                message: "expression is empty".into(),
            });
        }
        let mut p = Parser {
            toks,
            i: 0,
            slots: Vec::new(),
            in_slot: false,
            depth: 0,
        };
        let root = p.binary(0)?;
        if *p.peek() != Tok::End {
            return p.unexpected();
        }
        Ok(Expr {
            root,
            slots: p.slots,
        })
    }

    /// Referenced tag keys with their character positions, in source order (repeats included).
    pub fn refs_with_pos(&self) -> Vec<(String, usize)> {
        let mut out = Vec::new();
        // Source order: slots are numbered in source order but sit outside the root tree, so
        // merge by position.
        collect_refs(&self.root, &mut out);
        for s in &self.slots {
            collect_refs(&s.arg, &mut out);
        }
        out.sort_by_key(|r| r.1);
        out
    }

    /// Distinct referenced tag keys, in order of first appearance.
    pub fn refs(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (k, _) in self.refs_with_pos() {
            if !out.contains(&k) {
                out.push(k);
            }
        }
        out
    }

    /// True if the expression uses `integral`, `delta`, `prev` or `avg_today`.
    pub fn is_stateful(&self) -> bool {
        !self.slots.is_empty()
    }

    /// The whole expression is `integral(x)`: its stored value is the accumulator, so it can be
    /// restored from the tag's last value after a restart.
    pub fn is_pure_integral(&self) -> bool {
        matches!(self.root, Node::Slot(0))
            && self.slots.len() == 1
            && self.slots[0].func == StateFn::Integral
    }

    /// The whole expression is `avg_today(x)`: its stored value is today's running average, so
    /// it can be resumed after a restart from the tag's last value (see [`SlotState::with_avg`]).
    pub fn is_pure_day_avg(&self) -> bool {
        matches!(self.root, Node::Slot(0))
            && self.slots.len() == 1
            && self.slots[0].func == StateFn::DayAvg
    }

    /// True if any slot is `avg_today(..)` (its state depends on local midnight).
    pub fn uses_day_avg(&self) -> bool {
        self.slots.iter().any(|s| s.func == StateFn::DayAvg)
    }

    /// Stateless evaluation. Missing references and NaN/infinite results are errors;
    /// stateful functions give [`EvalError::Stateful`].
    pub fn eval(&self, vars: &dyn Fn(&str) -> Option<f64>) -> Result<f64, EvalError> {
        self.run(vars, None)
    }

    /// Evaluate with the outputs of the stateful slots (`slots[i]` for `self.slots[i]`; None =
    /// no value yet).
    pub fn eval_slots(
        &self,
        vars: &dyn Fn(&str) -> Option<f64>,
        slots: &[Option<f64>],
    ) -> Result<f64, EvalError> {
        self.run(vars, Some(slots))
    }

    /// Evaluate slot `i`'s argument (stateless).
    pub fn eval_slot_arg(
        &self,
        i: usize,
        vars: &dyn Fn(&str) -> Option<f64>,
    ) -> Result<f64, EvalError> {
        let env = Env {
            vars,
            slots: None,
            expr: self,
        };
        let v = env.eval(&self.slots[i].arg)?;
        if v.is_finite() {
            Ok(v)
        } else {
            Err(EvalError::NonFinite)
        }
    }

    fn run(
        &self,
        vars: &dyn Fn(&str) -> Option<f64>,
        slots: Option<&[Option<f64>]>,
    ) -> Result<f64, EvalError> {
        let env = Env {
            vars,
            slots,
            expr: self,
        };
        let v = env.eval(&self.root)?;
        if v.is_finite() {
            Ok(v)
        } else {
            Err(EvalError::NonFinite)
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Stateful helpers

/// Gaps longer than this (s) are not integrated across (the collector was down).
pub const INTEGRAL_MAX_GAP_S: f64 = 3600.0;

/// Local calendar day of `ts` in `tz` (days since 0001-01-01), the reset key of `avg_today`.
pub fn local_day(ts: chrono::DateTime<chrono::Utc>, tz: chrono_tz::Tz) -> i64 {
    use chrono::Datelike;
    i64::from(ts.with_timezone(&tz).date_naive().num_days_from_ce())
}

/// Seconds since local midnight of `ts` in `tz`.
pub fn secs_since_local_midnight(ts: chrono::DateTime<chrono::Utc>, tz: chrono_tz::Tz) -> f64 {
    use chrono::Timelike;
    let lt = ts.with_timezone(&tz);
    f64::from(lt.num_seconds_from_midnight()) + f64::from(lt.nanosecond() % 1_000_000_000) / 1e9
}

/// History for one stateful call site. Shared by the collector (live) and the server (backfill).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SlotState {
    /// Previous input: (time in seconds, value).
    pub prev: Option<(f64, f64)>,
    /// Integral accumulator (kWh).
    pub acc: f64,
    /// `avg_today`: local day being averaged, and its time-weighted area (value x s) and
    /// covered span (s).
    pub day: Option<i64>,
    pub area: f64,
    pub span: f64,
}

impl SlotState {
    /// A state whose integral continues from `acc`.
    pub fn with_acc(acc: f64) -> Self {
        SlotState {
            acc,
            ..Default::default()
        }
    }

    /// An `avg_today` state that continues day `day` from a running average `avg` covering
    /// `span` seconds (restart, or a backfill starting mid-day).
    pub fn with_avg(day: i64, avg: f64, span: f64) -> Self {
        SlotState {
            day: Some(day),
            area: avg * span,
            span,
            ..Default::default()
        }
    }

    fn day_avg(&self) -> Option<f64> {
        if self.span > 0.0 {
            Some(self.area / self.span)
        } else {
            self.prev.map(|(_, v)| v)
        }
    }

    /// Feed this evaluation's argument value `x` (None = unavailable) at time `t` (seconds),
    /// on local calendar day `day` (see [`local_day`]; only `avg_today` uses it), and return the
    /// slot's output. Samples at or before the previous time are ignored.
    pub fn step(&mut self, func: StateFn, t: f64, day: i64, x: Option<f64>) -> Option<f64> {
        let prev = self.prev;
        let x = match x {
            Some(x) if prev.is_none_or(|(pt, _)| t > pt) => x,
            // No (new) input: integral still reports its total, avg_today today's average;
            // the others have nothing.
            _ => {
                return match func {
                    StateFn::Integral => Some(self.acc),
                    StateFn::DayAvg if self.day == Some(day) => self.day_avg(),
                    _ => None,
                }
            }
        };
        self.prev = Some((t, x));
        if func == StateFn::DayAvg && self.day != Some(day) {
            // First sample of a new day: the average restarts from it.
            self.day = Some(day);
            self.area = 0.0;
            self.span = 0.0;
            return Some(x);
        }
        match func {
            StateFn::Integral => {
                if let Some((pt, pv)) = prev {
                    let dt = t - pt;
                    if dt <= INTEGRAL_MAX_GAP_S {
                        self.acc += (pv + x) / 2.0 * dt / 3_600_000.0;
                    }
                }
                Some(self.acc)
            }
            StateFn::Delta => prev.map(|(_, pv)| x - pv),
            StateFn::Prev => prev.map(|(_, pv)| pv),
            StateFn::DayAvg => {
                if let Some((pt, pv)) = prev {
                    let dt = t - pt;
                    if dt <= INTEGRAL_MAX_GAP_S {
                        self.area += (pv + x) / 2.0 * dt;
                        self.span += dt;
                    }
                }
                self.day_avg()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn vars() -> HashMap<&'static str, f64> {
        HashMap::from([
            ("pv_power", 2000.0),
            ("ac_power", 1900.0),
            ("a", 2.0),
            ("b", 3.0),
            ("zero", 0.0),
        ])
    }

    fn ev(src: &str) -> Result<f64, EvalError> {
        let v = vars();
        Expr::parse(src)
            .unwrap_or_else(|e| panic!("{src}: {e}"))
            .eval(&|k| v.get(k).copied())
    }

    fn val(src: &str) -> f64 {
        ev(src).unwrap_or_else(|e| panic!("{src}: {e}"))
    }

    fn perr(src: &str) -> ParseError {
        Expr::parse(src).expect_err(src)
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn numbers_and_refs() {
        assert_eq!(val("42"), 42.0);
        assert_eq!(val("1.5e3"), 1500.0);
        assert_eq!(val("2E-1"), 0.2);
        assert_eq!(val(".5"), 0.5);
        assert_eq!(val("pv_power * 0.1"), 200.0);
        assert!(close(val("pi"), std::f64::consts::PI));
        assert!(close(val("e"), std::f64::consts::E));
    }

    #[test]
    fn precedence() {
        assert_eq!(val("1 + 2 * 3"), 7.0);
        assert_eq!(val("(1 + 2) * 3"), 9.0);
        assert_eq!(val("10 - 4 - 3"), 3.0);
        assert_eq!(val("100 / 10 / 5"), 2.0);
        assert_eq!(val("7 % 4 * 2"), 6.0);
        assert_eq!(val("1 + 2 < 4"), 1.0);
        assert_eq!(val("1 < 2 == 1"), 1.0);
        assert_eq!(val("0 || 1 && 0"), 0.0);
        assert_eq!(val("1 || 0 && 0"), 1.0);
        assert_eq!(val("!0 + 1"), 2.0);
        assert_eq!(val("2 * -3"), -6.0);
        assert_eq!(val("--2"), 2.0);
        assert_eq!(val("+a"), 2.0);
    }

    #[test]
    fn power_is_right_associative_and_binds_tighter_than_unary() {
        assert_eq!(val("2 ^ 3 ^ 2"), 512.0);
        assert_eq!(val("-2 ^ 2"), -4.0);
        assert_eq!(val("(-2) ^ 2"), 4.0);
        assert_eq!(val("2 ^ -1"), 0.5);
        assert_eq!(val("2 * 3 ^ 2"), 18.0);
        assert_eq!(val("a^2 + b^2"), 13.0);
    }

    #[test]
    fn comparisons_and_logic() {
        for (s, want) in [
            ("a < b", 1.0),
            ("a <= 2", 1.0),
            ("a > b", 0.0),
            ("b >= 3", 1.0),
            ("a == 2", 1.0),
            ("a != 2", 0.0),
            ("a && b", 1.0),
            ("a && zero", 0.0),
            ("zero || zero", 0.0),
            ("!a", 0.0),
            ("!zero", 1.0),
        ] {
            assert_eq!(val(s), want, "{s}");
        }
        // Short-circuit: the right side is never evaluated.
        assert_eq!(val("zero && missing"), 0.0);
        assert_eq!(val("a || missing"), 1.0);
    }

    #[test]
    fn if_is_lazy() {
        assert_eq!(val("if(a > 1, 10, 20)"), 10.0);
        assert_eq!(val("if(zero, 10, 20)"), 20.0);
        assert_eq!(val("if(zero > 0, 1 / zero, 0)"), 0.0);
        assert_eq!(val("if(1, 5, missing_tag)"), 5.0);
        assert_eq!(val("if(pv_power > 50, 100 * ac_power / pv_power, 0)"), 95.0);
    }

    #[test]
    fn functions() {
        let cases: &[(&str, f64)] = &[
            ("abs(-3)", 3.0),
            ("sqrt(16)", 4.0),
            ("cbrt(27)", 3.0),
            ("exp(0)", 1.0),
            ("ln(e)", 1.0),
            ("log10(1000)", 3.0),
            ("log(8, 2)", 3.0),
            ("log(100)", 2.0),
            ("pow(2, 10)", 1024.0),
            ("min(3, 1, 2)", 1.0),
            ("max(3, 1, 2)", 3.0),
            ("min(5)", 5.0),
            ("sum(1, 2, 3, 4)", 10.0),
            ("avg(1, 2, 3, 4)", 2.5),
            ("clamp(5, 0, 3)", 3.0),
            ("clamp(-5, 0, 3)", 0.0),
            ("round(2.5)", 3.0),
            ("round(1.23456, 3)", 1.235),
            ("round(1234, -2)", 1200.0),
            ("floor(-1.5)", -2.0),
            ("ceil(1.2)", 2.0),
            ("sin(0)", 0.0),
            ("cos(0)", 1.0),
            ("tan(0)", 0.0),
            ("asin(1)", std::f64::consts::FRAC_PI_2),
            ("acos(1)", 0.0),
            ("atan(1)", std::f64::consts::FRAC_PI_4),
            ("atan2(1, 1)", std::f64::consts::FRAC_PI_4),
            ("sinh(0)", 0.0),
            ("cosh(0)", 1.0),
            ("tanh(0)", 0.0),
            ("hypot(3, 4)", 5.0),
            ("sign(-7)", -1.0),
            ("sign(0)", 0.0),
            ("sign(2)", 1.0),
            ("deg(pi)", 180.0),
            ("rad(180)", std::f64::consts::PI),
            ("sqrt(a^2 + b^2)", 13f64.sqrt()),
            ("100 * ac_power / max(pv_power, 1)", 95.0),
        ];
        for (s, want) in cases {
            assert!(close(val(s), *want), "{s} = {} want {want}", val(s));
        }
    }

    #[test]
    fn eval_errors() {
        assert_eq!(ev("nope + 1"), Err(EvalError::Missing("nope".into())));
        assert_eq!(ev("1 / zero"), Err(EvalError::NonFinite));
        assert_eq!(ev("sqrt(-1)"), Err(EvalError::NonFinite));
        assert_eq!(ev("ln(0)"), Err(EvalError::NonFinite));
        assert_eq!(ev("clamp(1, 3, 2)"), Err(EvalError::NonFinite));
        assert_eq!(ev("integral(a)"), Err(EvalError::Stateful("integral")));
        // Non-finite intermediates are fine when the final result is finite.
        assert_eq!(val("min(1 / zero, 4)"), 4.0);
    }

    #[test]
    fn parse_errors_have_positions() {
        let cases: &[(&str, usize, &str)] = &[
            ("", 0, "empty"),
            ("   ", 0, "empty"),
            ("1 +", 3, "end"),
            ("(1 + 2", 0, "unclosed"),
            ("1 + )", 4, "')'"),
            ("foo(1)", 0, "unknown function"),
            ("sqrt(1, 2)", 0, "takes 1"),
            ("min()", 0, "at least 1"),
            ("if(1, 2)", 0, "takes 3"),
            ("a $ b", 2, "unexpected character"),
            ("a & b", 2, "&&"),
            ("a = b", 2, "=="),
            ("[PV Power]", 0, "key"),
            ("2 3", 2, "unexpected number"),
            ("a b", 2, "unexpected name"),
            ("1..2", 0, "invalid number"),
            ("2x", 1, "after number"),
            ("integral(delta(a))", 9, "nested"),
            ("max(1,)", 6, "')'"),
            ("é + 1", 0, "unexpected character"),
            ("pv_power * é", 11, "unexpected character"),
        ];
        for (src, pos, msg) in cases {
            let e = perr(src);
            assert_eq!(e.position, *pos, "{src}: {e}");
            assert!(e.message.contains(msg), "{src}: {e}");
        }
        // Very deep nesting is rejected rather than overflowing the stack.
        let deep = "-".repeat(10_000) + "1";
        assert!(perr(&deep).message.contains("deeply"));
        let parens = "(".repeat(10_000) + "1" + &")".repeat(10_000);
        assert!(Expr::parse(&parens).is_err());
    }

    #[test]
    fn refs_in_order_and_distinct() {
        let e = Expr::parse("b + a * if(b > 0, integral(c), pi) + a").unwrap();
        assert_eq!(e.refs(), vec!["b", "a", "c"]);
        let pos: Vec<usize> = e.refs_with_pos().iter().map(|r| r.1).collect();
        assert_eq!(pos, vec![0, 4, 11, 27, 37]);
        assert!(Expr::parse("1 + 2").unwrap().refs().is_empty());
    }

    #[test]
    fn slots() {
        let e = Expr::parse("integral(load_power)").unwrap();
        assert!(e.is_stateful());
        assert!(e.is_pure_integral());
        let e = Expr::parse("delta(a) + prev(b * 2)").unwrap();
        assert_eq!(e.slots.len(), 2);
        assert_eq!(e.slots[0].func, StateFn::Delta);
        assert_eq!(e.slots[1].func, StateFn::Prev);
        assert!(!e.is_pure_integral());
        let v = vars();
        let get = |k: &str| v.get(k).copied();
        assert_eq!(e.eval_slot_arg(1, &get), Ok(6.0));
        assert_eq!(e.eval_slots(&get, &[Some(1.0), Some(10.0)]), Ok(11.0));
        assert_eq!(
            e.eval_slots(&get, &[None, Some(10.0)]),
            Err(EvalError::NoState("delta"))
        );
        assert!(!Expr::parse("2 * integral(a)").unwrap().is_pure_integral());
    }

    #[test]
    fn slot_state() {
        // 1000 W constant for one hour in 5 s steps = 1 kWh.
        let mut s = SlotState::default();
        let mut out = None;
        for i in 0..=720 {
            out = s.step(StateFn::Integral, i as f64 * 5.0, 0, Some(1000.0));
        }
        assert!(close(out.unwrap(), 1.0));
        // Trapezoid: 0 W -> 1000 W over 3600 s = 0.5 kWh.
        let mut s = SlotState::with_acc(10.0);
        assert_eq!(s.step(StateFn::Integral, 0.0, 0, Some(0.0)), Some(10.0));
        assert!(close(
            s.step(StateFn::Integral, 3600.0, 0, Some(1000.0)).unwrap(),
            10.5
        ));
        // Missing input: total stays; a long gap is not integrated.
        assert!(close(
            s.step(StateFn::Integral, 3605.0, 0, None).unwrap(),
            10.5
        ));
        assert!(close(
            s.step(StateFn::Integral, 20000.0, 0, Some(1000.0)).unwrap(),
            10.5
        ));
        // Repeated timestamps are ignored.
        assert!(close(
            s.step(StateFn::Integral, 20000.0, 0, Some(5e9)).unwrap(),
            10.5
        ));

        let mut d = SlotState::default();
        assert_eq!(d.step(StateFn::Delta, 0.0, 0, Some(5.0)), None);
        assert_eq!(d.step(StateFn::Delta, 5.0, 0, Some(8.0)), Some(3.0));
        assert_eq!(d.step(StateFn::Delta, 10.0, 0, None), None);
        assert_eq!(d.step(StateFn::Delta, 15.0, 0, Some(7.0)), Some(-1.0));
        let mut a = SlotState::default();
        // Day 1: 10 for 1 h, a ramp to 30 over 30 min (avg 20), then 30 for 30 min -> 17.5.
        assert_eq!(a.step(StateFn::DayAvg, 0.0, 1, Some(10.0)), Some(10.0));
        assert_eq!(a.step(StateFn::DayAvg, 3600.0, 1, Some(10.0)), Some(10.0));
        let v = a.step(StateFn::DayAvg, 5400.0, 1, Some(30.0)).unwrap();
        assert!((v - 72000.0 / 5400.0).abs() < 1e-12, "{v}");
        let v = a.step(StateFn::DayAvg, 7200.0, 1, Some(30.0)).unwrap();
        assert!((v - 17.5).abs() < 1e-12, "{v}");
        // Missing input keeps reporting today's average.
        assert!((a.step(StateFn::DayAvg, 7205.0, 1, None).unwrap() - 17.5).abs() < 1e-12);
        // A long gap is not averaged across.
        let v = a.step(StateFn::DayAvg, 20000.0, 1, Some(1000.0)).unwrap();
        assert!((v - 17.5).abs() < 1e-12, "{v}");
        // New day restarts from the first sample.
        assert_eq!(a.step(StateFn::DayAvg, 20005.0, 2, Some(4.0)), Some(4.0));
        assert_eq!(a.step(StateFn::DayAvg, 20010.0, 2, Some(6.0)), Some(5.0));
        // Missing input on a day without data has nothing.
        assert_eq!(a.step(StateFn::DayAvg, 20015.0, 3, None), None);
        // Resuming from a stored average: 10 over 100 s, then 20 for 100 s -> 15.
        let mut r = SlotState::with_avg(7, 10.0, 100.0);
        assert_eq!(r.step(StateFn::DayAvg, 500.0, 7, Some(20.0)), Some(10.0));
        let v = r.step(StateFn::DayAvg, 600.0, 7, Some(20.0)).unwrap();
        assert!((v - 15.0).abs() < 1e-12, "{v}");
        let mut p = SlotState::default();
        assert_eq!(p.step(StateFn::Prev, 0.0, 0, Some(5.0)), None);
        assert_eq!(p.step(StateFn::Prev, 5.0, 0, Some(8.0)), Some(5.0));
    }

    #[test]
    fn reserved_names() {
        assert!(is_reserved("pi"));
        assert!(is_reserved("integral"));
        assert!(is_reserved("if"));
        assert!(!is_reserved("pv_power"));
    }
}
