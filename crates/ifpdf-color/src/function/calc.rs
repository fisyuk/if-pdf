//! Type 4 — a PostScript calculator (§3.4, F3, F4). Parsing — without recursion on the stack beyond
//! `function_depth`; computation — in float, transcendentals — `libm` in double (decision
//! 2026-11-28).
use super::{Broken, Fault, Function, Kind, Node, Quirks, Reader, clamp, clip_output};
use crate::{Error, Reading};

/// The largest depth of the operand stack (§3.4).
const STACK: usize = 256;

thread_local! {
    /// The operand stack of this thread's evaluations, kept between calls: building its 256 slots
    /// anew per call was the cost of a type 1 shading piece (brief S1-193, D4). A call takes it
    /// and gives it back; a nested call, if any, builds its own.
    static SPARE: std::cell::Cell<Option<Box<Stack>>> = const { std::cell::Cell::new(None) };
}

/// The length of a number token that gs reads (F3).
const TOKEN: usize = 16;

/// Degrees to radians.
const RADIANS: f64 = std::f64::consts::PI / 180.0;

/// An operator of the program.
#[derive(Clone, Debug, PartialEq)]
enum Op {
    Int(i32),
    Real(f32),
    Bool(bool),
    If(Vec<Op>),
    IfElse(Vec<Op>, Vec<Op>),
    Abs,
    Add,
    Atan,
    Ceiling,
    Cos,
    Cvi,
    Cvr,
    Div,
    Exp,
    Floor,
    Idiv,
    Ln,
    Log,
    Mod,
    Mul,
    Neg,
    Round,
    Sin,
    Sqrt,
    Sub,
    Truncate,
    And,
    Bitshift,
    Eq,
    Ge,
    Gt,
    Le,
    Lt,
    Ne,
    Not,
    Or,
    Xor,
    Copy,
    Dup,
    Exch,
    Index,
    Pop,
    Roll,
}

fn operator(name: &[u8]) -> Option<Op> {
    Some(match name {
        b"abs" => Op::Abs,
        b"add" => Op::Add,
        b"atan" => Op::Atan,
        b"ceiling" => Op::Ceiling,
        b"cos" => Op::Cos,
        b"cvi" => Op::Cvi,
        b"cvr" => Op::Cvr,
        b"div" => Op::Div,
        b"exp" => Op::Exp,
        b"floor" => Op::Floor,
        b"idiv" => Op::Idiv,
        b"ln" => Op::Ln,
        b"log" => Op::Log,
        b"mod" => Op::Mod,
        b"mul" => Op::Mul,
        b"neg" => Op::Neg,
        b"round" => Op::Round,
        b"sin" => Op::Sin,
        b"sqrt" => Op::Sqrt,
        b"sub" => Op::Sub,
        b"truncate" => Op::Truncate,
        b"and" => Op::And,
        b"bitshift" => Op::Bitshift,
        b"eq" => Op::Eq,
        b"false" => Op::Bool(false),
        b"ge" => Op::Ge,
        b"gt" => Op::Gt,
        b"le" => Op::Le,
        b"lt" => Op::Lt,
        b"ne" => Op::Ne,
        b"not" => Op::Not,
        b"or" => Op::Or,
        b"true" => Op::Bool(true),
        b"xor" => Op::Xor,
        b"copy" => Op::Copy,
        b"dup" => Op::Dup,
        b"exch" => Op::Exch,
        b"index" => Op::Index,
        b"pop" => Op::Pop,
        b"roll" => Op::Roll,
        _ => return None,
    })
}

/// A parsed program.
#[derive(Debug)]
pub struct Program {
    ops: Vec<Op>,
}

/// A parse element: an operator, a procedure before `if`/`ifelse`, or `if`, `ifelse` themselves.
enum Item {
    Op(Op),
    Proc(Vec<Op>),
    If,
    IfElse,
}

/// A PDF space (Table 1) and the program delimiters.
fn space(byte: u8) -> bool {
    matches!(byte, 0 | 9 | 10 | 12 | 13 | 32)
}

/// A number token: only digits, `-` and `.` (§3.4, 'Parsing').
fn numeric(token: &[u8]) -> bool {
    !token.is_empty()
        && token
            .iter()
            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'.'))
}

/// The prefix `[-]digits[.digits]`, as `atoi` and `atof` read it.
fn prefix(token: &[u8]) -> &[u8] {
    let mut end = 0;
    if token.first() == Some(&b'-') {
        end = 1;
    }
    while token.get(end).is_some_and(u8::is_ascii_digit) {
        end += 1;
    }
    if token.get(end) == Some(&b'.') {
        end += 1;
        while token.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
    }
    token.get(..end).unwrap_or_default()
}

/// A program number as gs reads it (F3): a part before the point with a sign longer than 16
/// characters — a creation error; otherwise the token is cut to 16 characters; with a point —
/// `atof`, then float; without a point — `atoi`.
fn number(token: &[u8], quirks: &mut Quirks) -> Result<Op, Broken> {
    let whole = token.iter().position(|&b| b == b'.').unwrap_or(token.len());
    if whole > TOKEN {
        return Err(Broken(
            "type 4 program number is longer than the parse limit",
        ));
    }
    let cut = token.get(..TOKEN.min(token.len())).unwrap_or(token);
    if cut.len() < token.len() {
        *quirks |= Quirks::LONG_NUMBER;
    }
    let text = std::str::from_utf8(prefix(cut)).unwrap_or("");
    if token.contains(&b'.') {
        let value = match text {
            "" | "-" | "." | "-." => 0.0,
            _ => text.parse::<f64>().unwrap_or(0.0),
        };
        Ok(Op::Real(value as f32))
    } else {
        let value = match text {
            "" | "-" => 0,
            _ => text.parse::<i64>().unwrap_or(0),
        };
        Ok(Op::Int(value as i32))
    }
}

pub(super) fn parse(
    reader: &mut Reader<'_>,
    node: &Node,
    mut base: Function,
) -> Result<Result<Function, Broken>, Error> {
    let Some(range) = &base.range else {
        return Ok(Err(Broken("type 4 function has no /Range")));
    };
    let outputs = range.len() / 2;
    // The needed amount is `function_bytes` + 1, but not more than the remainder of `decoded`: a
    // short program does not run into the remainder (diff review of steps 5–6, item 5); a `decoded`
    // refusal — only if the program is longer than the remainder.
    let limit = reader.limits.function_bytes;
    let need = limit.saturating_add(1).min(reader.work.left());
    let (text, produced) = reader.decode_measured(node, need, "function_bytes")?;
    if text.len() > limit {
        return Err(Error::Limit {
            what: "function_bytes",
            need: text.len() as u64,
            limit: limit as u64,
        });
    }
    if produced > text.len() {
        return Err(Error::Limit {
            what: "decoded",
            need: produced as u64,
            limit: reader.limits.decoded as u64,
        });
    }
    let mut quirks = Quirks::NONE;
    let program = match program(
        &text,
        reader.limits.function_depth,
        reader.reading,
        &mut quirks,
    )? {
        Ok(program) => program,
        Err(broken) => return Ok(Err(broken)),
    };
    let (count, memory) = measure(&program.ops);
    base.quirks |= quirks;
    base.outputs = outputs;
    base.cost = count.max(1);
    base.memory = memory;
    base.kind = Kind::Calculator(program);
    Ok(Ok(base))
}

/// Operators (with nested ones) and the memory estimate.
fn measure(ops: &[Op]) -> (u64, usize) {
    let mut count = 0u64;
    let mut memory = 0usize;
    let mut stack = vec![ops];
    while let Some(list) = stack.pop() {
        count += list.len() as u64;
        memory += std::mem::size_of_val(list);
        for op in list {
            match op {
                Op::If(body) => stack.push(body),
                Op::IfElse(yes, no) => {
                    stack.push(yes);
                    stack.push(no);
                }
                _ => {}
            }
        }
    }
    (count, memory)
}

/// Parsing the program text; `Err` — the nesting limit.
fn program(
    text: &[u8],
    depth: usize,
    reading: Reading,
    quirks: &mut Quirks,
) -> Result<Result<Program, Broken>, Error> {
    let mut frames: Vec<Vec<Item>> = Vec::new();
    let mut done: Option<Vec<Op>> = None;
    let mut at = 0;
    while at < text.len() {
        let Some(&byte) = text.get(at) else { break };
        if space(byte) {
            at += 1;
            continue;
        }
        if byte == b'%' {
            while text.get(at).is_some_and(|&b| b != b'\n' && b != b'\r') {
                at += 1;
            }
            continue;
        }
        if done.is_some() {
            return Ok(Err(Broken("text after the type 4 program")));
        }
        if byte == b'{' {
            if frames.len() >= depth.max(1) {
                return Err(Error::Limit {
                    what: "function_depth",
                    need: frames.len() as u64 + 1,
                    limit: depth as u64,
                });
            }
            frames.push(Vec::new());
            at += 1;
            continue;
        }
        if byte == b'}' {
            at += 1;
            let Some(items) = frames.pop() else {
                return Ok(Err(Broken("extra } in the type 4 program")));
            };
            let ops = match fold(items, quirks) {
                Ok(ops) => ops,
                Err(broken) => return Ok(Err(broken)),
            };
            match frames.last_mut() {
                Some(parent) => parent.push(Item::Proc(ops)),
                None => done = Some(ops),
            }
            continue;
        }
        let start = at;
        while text
            .get(at)
            .is_some_and(|&b| !space(b) && b != b'{' && b != b'}' && b != b'%')
        {
            at += 1;
        }
        let token = text.get(start..at).unwrap_or_default();
        let Some(frame) = frames.last_mut() else {
            return Ok(Err(Broken("type 4 program does not start with {")));
        };
        if token == b"if" || token == b"ifelse" {
            frame.push(if token == b"if" {
                Item::If
            } else {
                Item::IfElse
            });
            continue;
        }
        let op = if numeric(token) {
            match number(token, quirks) {
                Ok(op) => op,
                Err(broken) => return Ok(Err(broken)),
            }
        } else {
            match operator(token) {
                Some(op) => op,
                None if token.len() == 8 && reading == Reading::Gs => {
                    *quirks |= Quirks::EIGHT_LETTERS;
                    Op::Truncate
                }
                None => return Ok(Err(Broken("unknown type 4 operator"))),
            }
        };
        frame.push(Item::Op(op));
    }
    match done {
        Some(ops) if frames.is_empty() => Ok(Ok(Program { ops })),
        _ => Ok(Err(Broken("type 4 program is not closed"))),
    }
}

/// Procedures — only before `if` (one) and `ifelse` (two). `if`, `ifelse` without procedures gs
/// silently skips (measurement V4 `measurements.md`, `m_logic.py`): the stack does not change — the
/// oddity `BARE_IF`. Other wrong forms — a creation error.
fn fold(items: Vec<Item>, quirks: &mut Quirks) -> Result<Vec<Op>, Broken> {
    let mut ops = Vec::with_capacity(items.len());
    let mut procs: Vec<Vec<Op>> = Vec::new();
    for item in items {
        match item {
            Item::Proc(body) => {
                if procs.len() == 2 {
                    return Err(Broken("type 4 procedure is not before if or ifelse"));
                }
                procs.push(body);
            }
            Item::If | Item::IfElse if procs.is_empty() => *quirks |= Quirks::BARE_IF,
            Item::If => {
                let body = procs.pop();
                match (body, procs.is_empty()) {
                    (Some(body), true) => ops.push(Op::If(body)),
                    _ => return Err(Broken("if without one procedure")),
                }
            }
            Item::IfElse => {
                let no = procs.pop();
                let yes = procs.pop();
                match (yes, no) {
                    (Some(yes), Some(no)) => ops.push(Op::IfElse(yes, no)),
                    _ => return Err(Broken("ifelse without two procedures")),
                }
            }
            Item::Op(op) => {
                if !procs.is_empty() {
                    return Err(Broken("type 4 procedure is not before if or ifelse"));
                }
                ops.push(op);
            }
        }
    }
    if !procs.is_empty() {
        return Err(Broken("type 4 procedure is not before if or ifelse"));
    }
    Ok(ops)
}

/// A stack value. A boolean is a pair: as in gs (an integer: true 1, false 0, a condition — 'not
/// 0'; `not` is bitwise, `true not` — −2, also true — measurement V2 `measurements.md`) and by the
/// standard (logical).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Value {
    Int(i32),
    Real(f32),
    Bool(i32, bool),
}

fn truth(value: bool) -> Value {
    Value::Bool(i32::from(value), value)
}

impl Value {
    fn real(self) -> Result<f32, Fault> {
        match self {
            Value::Int(value) => Ok(value as f32),
            Value::Real(value) => Ok(value),
            Value::Bool(..) => Err(Fault::Type),
        }
    }

    fn int(self) -> Result<i32, Fault> {
        match self {
            Value::Int(value) => Ok(value),
            _ => Err(Fault::Type),
        }
    }
}

/// An operand stack of fixed depth (§3.4): without allocations for the computation (brief R2).
struct Stack {
    values: [Value; STACK],
    len: usize,
}

impl Stack {
    fn new() -> Stack {
        Stack {
            values: [Value::Int(0); STACK],
            len: 0,
        }
    }

    fn len(&self) -> usize {
        self.len
    }

    fn as_slice(&self) -> &[Value] {
        self.values.get(..self.len).unwrap_or_default()
    }

    fn as_mut_slice(&mut self) -> &mut [Value] {
        self.values.get_mut(..self.len).unwrap_or_default()
    }

    /// Push; full — `false`.
    fn push(&mut self, value: Value) -> bool {
        match self.values.get_mut(self.len) {
            Some(slot) => {
                *slot = value;
                self.len += 1;
                true
            }
            None => false,
        }
    }

    fn pop(&mut self) -> Option<Value> {
        let value = self
            .len
            .checked_sub(1)
            .and_then(|top| self.values.get(top).copied())?;
        self.len -= 1;
        Some(value)
    }

    fn last(&self) -> Option<&Value> {
        self.as_slice().last()
    }

    /// Repeat the top `n` values (`copy`); the caller checked the depth.
    fn copy_top(&mut self, n: usize) {
        let from = self.len - n;
        self.values.copy_within(from..self.len, self.len);
        self.len += n;
    }
}

struct Machine {
    stack: Box<Stack>,
    quirks: Quirks,
}

impl Machine {
    fn push(&mut self, value: Value) -> Result<(), Fault> {
        if self.stack.push(value) {
            Ok(())
        } else {
            Err(Fault::StackOverflow)
        }
    }

    fn pop(&mut self) -> Result<Value, Fault> {
        self.stack.pop().ok_or(Fault::StackUnderflow)
    }

    fn pair(&mut self) -> Result<(Value, Value), Fault> {
        let b = self.pop()?;
        let a = self.pop()?;
        Ok((a, b))
    }

    /// The condition of `if`, `ifelse` is a logical value by the standard (S5, ISO 32000-1
    /// §7.10.5.1: the operators are as in PostScript, `not` of a boolean is logical negation);
    /// where gs (a boolean is an integer 0/1, `not` is bitwise, the condition — 'not 0',
    /// measurement V2) would decide differently — the oddity `NOT_BOOL`.
    fn condition(&mut self) -> Result<bool, Fault> {
        match self.pop()? {
            Value::Bool(gs, standard) => {
                if (gs != 0) != standard {
                    self.quirks |= Quirks::NOT_BOOL;
                }
                Ok(standard)
            }
            _ => Err(Fault::Type),
        }
    }

    fn run(&mut self, ops: &[Op]) -> Result<(), Fault> {
        for op in ops {
            self.step(op)?;
        }
        Ok(())
    }

    fn step(&mut self, op: &Op) -> Result<(), Fault> {
        use Value::{Bool, Int, Real};
        match op {
            Op::Int(value) => self.push(Int(*value)),
            Op::Real(value) => self.push(Real(*value)),
            Op::Bool(value) => self.push(truth(*value)),
            Op::If(body) => {
                if self.condition()? {
                    self.run(body)
                } else {
                    Ok(())
                }
            }
            Op::IfElse(yes, no) => {
                if self.condition()? {
                    self.run(yes)
                } else {
                    self.run(no)
                }
            }
            Op::Add | Op::Sub | Op::Mul => {
                let (a, b) = self.pair()?;
                let value = match (a, b) {
                    (Int(x), Int(y)) => {
                        let exact = match op {
                            Op::Add => x.checked_add(y),
                            Op::Sub => x.checked_sub(y),
                            _ => x.checked_mul(y),
                        };
                        match exact {
                            Some(value) => Int(value),
                            None => Real(float_op(op, x as f32, y as f32)),
                        }
                    }
                    _ => Real(float_op(op, a.real()?, b.real()?)),
                };
                self.push(value)
            }
            Op::Div => {
                let (a, b) = self.pair()?;
                let (x, y) = (a.real()?, b.real()?);
                if y == 0.0 {
                    return Err(Fault::DivideByZero);
                }
                self.push(Real(x / y))
            }
            Op::Idiv | Op::Mod => {
                let (a, b) = self.pair()?;
                let (x, y) = (a.int()?, b.int()?);
                let value = match op {
                    Op::Idiv => x.checked_div(y),
                    _ => x.checked_rem(y),
                };
                self.push(Int(value.ok_or(Fault::DivideByZero)?))
            }
            Op::Neg => match self.pop()? {
                Int(x) => self.push(x.checked_neg().map_or(Real(-(x as f32)), Int)),
                Real(x) => self.push(Real(-x)),
                Bool(..) => Err(Fault::Type),
            },
            Op::Abs => match self.pop()? {
                Int(x) => self.push(x.checked_abs().map_or(Real((x as f32).abs()), Int)),
                Real(x) => self.push(Real(x.abs())),
                Bool(..) => Err(Fault::Type),
            },
            Op::Ceiling | Op::Floor | Op::Truncate | Op::Round => match self.pop()? {
                Int(x) => self.push(Int(x)),
                Real(x) => self.push(Real(match op {
                    Op::Ceiling => x.ceil(),
                    Op::Floor => x.floor(),
                    Op::Truncate => x.trunc(),
                    _ => (f64::from(x) + 0.5).floor() as f32,
                })),
                Bool(..) => Err(Fault::Type),
            },
            Op::Sqrt => {
                let x = f64::from(self.pop()?.real()?);
                if x < 0.0 {
                    return Err(Fault::Undefined);
                }
                self.push(Real(x.sqrt() as f32))
            }
            Op::Ln | Op::Log => {
                let x = f64::from(self.pop()?.real()?);
                if x < 0.0 {
                    return Err(Fault::Undefined);
                }
                let value = if *op == Op::Ln {
                    libm::log(x)
                } else {
                    libm::log10(x)
                };
                self.push(Real(value as f32))
            }
            Op::Sin | Op::Cos => {
                let x = f64::from(self.pop()?.real()?) * RADIANS;
                let value = if *op == Op::Sin {
                    libm::sin(x)
                } else {
                    libm::cos(x)
                };
                self.push(Real(value as f32))
            }
            Op::Atan => {
                let (a, b) = self.pair()?;
                let (num, den) = (f64::from(a.real()?), f64::from(b.real()?));
                if num == 0.0 && den == 0.0 {
                    return Err(Fault::Undefined);
                }
                let mut degrees = libm::atan2(num, den) / RADIANS;
                if degrees < 0.0 {
                    degrees += 360.0;
                }
                self.push(Real(degrees as f32))
            }
            Op::Exp => {
                let (a, b) = self.pair()?;
                let value = libm::pow(f64::from(a.real()?), f64::from(b.real()?));
                if value.is_nan() {
                    return Err(Fault::Undefined);
                }
                self.push(Real(value as f32))
            }
            Op::Cvi => match self.pop()? {
                Int(x) => self.push(Int(x)),
                Real(x) => self.push(Int(x.trunc() as i32)),
                Bool(..) => Err(Fault::Type),
            },
            Op::Cvr => {
                let x = self.pop()?.real()?;
                self.push(Real(x))
            }
            Op::And | Op::Or | Op::Xor => {
                let (a, b) = self.pair()?;
                let value = match (a, b) {
                    (Int(x), Int(y)) => Int(match op {
                        Op::And => x & y,
                        Op::Or => x | y,
                        _ => x ^ y,
                    }),
                    (Bool(x, a), Bool(y, b)) => match op {
                        Op::And => Bool(x & y, a & b),
                        Op::Or => Bool(x | y, a | b),
                        _ => Bool(x ^ y, a ^ b),
                    },
                    // A boolean below, an integer on top: gs silently counts over integers (a
                    // boolean — 0/1 or −2 after `not`), the result is a boolean with this integer,
                    // true — 'not 0' (measurement V4). The standard has none — the logical value is
                    // the same.
                    (Bool(x, _), Int(y)) => {
                        self.quirks |= Quirks::BOOL_INT;
                        let value = match op {
                            Op::And => x & y,
                            Op::Or => x | y,
                            _ => x ^ y,
                        };
                        Bool(value, value != 0)
                    }
                    _ => return Err(Fault::Type),
                };
                self.push(value)
            }
            Op::Not => match self.pop()? {
                Int(x) => self.push(Int(!x)),
                // gs: bitwise ~ over 0/1 — `not` of true gives −2, also true (V2).
                Bool(x, a) => self.push(Bool(!x, !a)),
                Real(_) => Err(Fault::Type),
            },
            Op::Bitshift => {
                let (a, b) = self.pair()?;
                let (x, n) = (a.int()?, b.int()?);
                let value = if n >= 32 || n <= -32 {
                    0
                } else if n >= 0 {
                    x.wrapping_shl(n as u32)
                } else {
                    ((x as u32) >> (-n) as u32) as i32
                };
                self.push(Int(value))
            }
            Op::Eq | Op::Ne => {
                let (a, b) = self.pair()?;
                // Booleans: gs compares integers (−2 ≠ 0 and ≠ 1, V2), the standard — values.
                let (gs, standard) = match (a, b) {
                    (Int(x), Int(y)) => (x == y, x == y),
                    (Bool(x, p), Bool(y, q)) => (x == y, p == q),
                    // A boolean with a number — an evaluation error: gs has 'error executing PDF
                    // token', painting is cancelled (diff review of step 4, item 3).
                    (Bool(..), _) | (_, Bool(..)) => return Err(Fault::Type),
                    _ => {
                        let equal = a.real()? == b.real()?;
                        (equal, equal)
                    }
                };
                let ne = *op == Op::Ne;
                self.push(Bool(i32::from(gs != ne), standard != ne))
            }
            Op::Ge | Op::Gt | Op::Le | Op::Lt => {
                let (a, b) = self.pair()?;
                let order = match (a, b) {
                    (Int(x), Int(y)) => x.partial_cmp(&y),
                    _ => a.real()?.partial_cmp(&b.real()?),
                };
                use std::cmp::Ordering::{Equal, Greater, Less};
                let value = match (op, order) {
                    (_, None) => false,
                    (Op::Ge, Some(order)) => matches!(order, Greater | Equal),
                    (Op::Gt, Some(order)) => order == Greater,
                    (Op::Le, Some(order)) => matches!(order, Less | Equal),
                    (_, Some(order)) => order == Less,
                };
                self.push(truth(value))
            }
            Op::Dup => {
                let top = *self.stack.last().ok_or(Fault::StackUnderflow)?;
                self.push(top)
            }
            Op::Exch => {
                let (a, b) = self.pair()?;
                self.push(b)?;
                self.push(a)
            }
            Op::Pop => self.pop().map(|_| ()),
            Op::Copy => {
                let n = self.pop()?.int()?;
                let n = usize::try_from(n).map_err(|_| Fault::Range)?;
                if n > self.stack.len() {
                    return Err(Fault::Range);
                }
                if self.stack.len() + n > STACK {
                    return Err(Fault::StackOverflow);
                }
                self.stack.copy_top(n);
                Ok(())
            }
            Op::Index => {
                let n = self.pop()?.int()?;
                let n = usize::try_from(n).map_err(|_| Fault::Range)?;
                if n >= self.stack.len() {
                    return Err(Fault::Range);
                }
                let value = self
                    .stack
                    .as_slice()
                    .get(self.stack.len() - 1 - n)
                    .copied()
                    .ok_or(Fault::Range)?;
                self.push(value)
            }
            Op::Roll => {
                let j = self.pop()?.int()?;
                let n = self.pop()?.int()?;
                let n = usize::try_from(n).map_err(|_| Fault::Range)?;
                if n > self.stack.len() {
                    return Err(Fault::Range);
                }
                if n > 0 {
                    let from = self.stack.len() - n;
                    let shift = (i64::from(j)).rem_euclid(n as i64) as usize;
                    if let Some(window) = self.stack.as_mut_slice().get_mut(from..) {
                        window.rotate_right(shift);
                    }
                }
                Ok(())
            }
        }
    }
}

fn float_op(op: &Op, x: f32, y: f32) -> f32 {
    match op {
        Op::Add => x + y,
        Op::Sub => x - y,
        _ => x * y,
    }
}

impl Program {
    /// Evaluation (§3.4): inputs — float onto the stack, clamped to `/Domain` (S4; gs does not
    /// clamp, F4); the result — the top n stack values, clamped by its own `/Range` (S3; gs — no).
    pub(super) fn eval(
        &self,
        domain: &[f32],
        range: Option<&[f32]>,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<Quirks, Fault> {
        let mut stack = SPARE
            .with(std::cell::Cell::take)
            .unwrap_or_else(|| Box::new(Stack::new()));
        // Only the slots below `len` are ever read: an empty stack whatever its old slots hold.
        stack.len = 0;
        let mut machine = Machine {
            stack,
            quirks: Quirks::NONE,
        };
        let result = self.eval_on(&mut machine, domain, range, input, output);
        SPARE.with(|spare| spare.set(Some(machine.stack)));
        result
    }

    /// [`Program::eval`] on the machine `machine` with an empty stack.
    fn eval_on(
        &self,
        machine: &mut Machine,
        domain: &[f32],
        range: Option<&[f32]>,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<Quirks, Fault> {
        let mut quirks = Quirks::NONE;
        let inputs = domain.len() / 2;
        // S4, ISO 32000-1 §7.10.1, Table 38: 'Input values outside the declared domain shall be
        // clipped' — the input is clamped to `/Domain`; gs does not clamp (F4).
        for (d, &x) in input.iter().take(inputs).enumerate() {
            let clipped = clamp(x, domain, d);
            if clipped != x {
                quirks |= Quirks::DOMAIN4;
            }
            machine.push(Value::Real(clipped))?;
        }
        machine.run(&self.ops)?;
        quirks |= machine.quirks;
        let outputs = range.map_or(0, |range| range.len() / 2);
        if machine.stack.len() < outputs {
            return Err(Fault::FewResults);
        }
        let from = machine.stack.len() - outputs;
        for (j, (out, value)) in output
            .iter_mut()
            .zip(machine.stack.as_slice().iter().skip(from))
            .enumerate()
        {
            let value = match value {
                Value::Bool(..) => return Err(Fault::BoolResult),
                Value::Int(value) => *value as f32,
                Value::Real(value) => *value,
            };
            // S3, Table 38: 'Output values outside the declared range shall be clipped'; gs does
            // not clamp (F1).
            *out = match range {
                Some(range) => {
                    let (clipped, odd) = clip_output(value, range, j);
                    quirks |= odd;
                    clipped
                }
                None => value,
            };
        }
        Ok(quirks)
    }
}
