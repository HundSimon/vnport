// SPDX-License-Identifier: GPL-3.0-or-later
//! Parameter values and the small expression language of Param/If/conditions.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Val {
    Bool(bool),
    Num(f64),
    Str(String),
}

impl Val {
    pub fn truthy(&self) -> bool {
        match self {
            Val::Bool(b) => *b,
            Val::Num(n) => *n != 0.0,
            Val::Str(s) => !s.is_empty() && !s.eq_ignore_ascii_case("false"),
        }
    }
    pub fn num(&self) -> f64 {
        match self {
            Val::Bool(b) => *b as i32 as f64,
            Val::Num(n) => *n,
            Val::Str(s) => s.trim().parse().unwrap_or(0.0),
        }
    }
    pub fn text(&self) -> String {
        match self {
            Val::Bool(b) => if *b { "true".into() } else { "false".into() },
            Val::Num(n) => {
                if n.fract() == 0.0 {
                    format!("{}", *n as i64)
                } else {
                    format!("{n}")
                }
            }
            Val::Str(s) => s.clone(),
        }
    }
    /// A value from the Param sheet's Type and Value columns.
    pub fn parse_typed(kind: &str, v: &str) -> Val {
        match kind.to_ascii_lowercase().as_str() {
            "bool" => Val::Bool(v.trim().eq_ignore_ascii_case("true")),
            "int" | "float" => Val::Num(v.trim().parse().unwrap_or(0.0)),
            _ => Val::Str(v.to_string()),
        }
    }
}

pub type Params = BTreeMap<String, Val>;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Id(String),
    Num(f64),
    Str(String),
    Op(&'static str),
}

const OPS: [&str; 18] = ["==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "=", "<", ">", "!", "+", "-", "*", "/", "(", ")"];

fn lex(s: &str) -> Vec<Tok> {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch == '"' || ch == '\'' {
            let mut j = i + 1;
            let mut t = String::new();
            while j < c.len() && c[j] != ch {
                t.push(c[j]);
                j += 1;
            }
            out.push(Tok::Str(t));
            i = j + 1;
        } else if let Some(op) = OPS.iter().find(|op| {
            let oc: Vec<char> = op.chars().collect();
            c[i..].starts_with(&oc)
        }) {
            out.push(Tok::Op(op));
            i += op.len();
        } else {
            let mut j = i;
            while j < c.len() && !c[j].is_whitespace() && !"=!<>&|+-*/()\"'".contains(c[j]) {
                j += 1;
            }
            if j == i {
                j += 1;
            }
            // A name may start with a digit ("102_Card_302"): only a word that
            // is a number as a whole is one.
            let w: String = c[i..j].iter().collect();
            let digits = w.starts_with(|d: char| d.is_ascii_digit() || d == '.');
            out.push(match w.parse::<f64>() {
                Ok(n) if digits => Tok::Num(n),
                _ => Tok::Id(w),
            });
            i = j;
        }
    }
    out
}

struct P<'a> {
    t: Vec<Tok>,
    i: usize,
    params: &'a Params,
}

impl P<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }
    fn eat(&mut self, op: &'static str) -> bool {
        if self.peek() == Some(&Tok::Op(op)) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn or(&mut self) -> Val {
        let mut a = self.and();
        while self.eat("||") {
            let b = self.and();
            a = Val::Bool(a.truthy() || b.truthy());
        }
        a
    }
    fn and(&mut self) -> Val {
        let mut a = self.cmp();
        while self.eat("&&") {
            let b = self.cmp();
            a = Val::Bool(a.truthy() && b.truthy());
        }
        a
    }
    fn cmp(&mut self) -> Val {
        let a = self.add();
        for op in ["==", "!=", "<=", ">=", "<", ">"] {
            if self.eat(op) {
                let b = self.add();
                return Val::Bool(match op {
                    "==" => eq(&a, &b),
                    "!=" => !eq(&a, &b),
                    "<" => a.num() < b.num(),
                    ">" => a.num() > b.num(),
                    "<=" => a.num() <= b.num(),
                    _ => a.num() >= b.num(),
                });
            }
        }
        a
    }
    fn add(&mut self) -> Val {
        let mut a = self.mul();
        loop {
            if self.eat("+") {
                let b = self.mul();
                a = match (&a, &b) {
                    (Val::Str(x), _) => Val::Str(format!("{x}{}", b.text())),
                    (_, Val::Str(y)) => Val::Str(format!("{}{y}", a.text())),
                    _ => Val::Num(a.num() + b.num()),
                };
            } else if self.eat("-") {
                let b = self.mul();
                a = Val::Num(a.num() - b.num());
            } else {
                return a;
            }
        }
    }
    fn mul(&mut self) -> Val {
        let mut a = self.unary();
        loop {
            if self.eat("*") {
                a = Val::Num(a.num() * self.unary().num());
            } else if self.eat("/") {
                let b = self.unary().num();
                a = Val::Num(if b == 0.0 { 0.0 } else { a.num() / b });
            } else {
                return a;
            }
        }
    }
    fn unary(&mut self) -> Val {
        if self.eat("!") {
            return Val::Bool(!self.unary().truthy());
        }
        if self.eat("-") {
            return Val::Num(-self.unary().num());
        }
        if self.eat("(") {
            let v = self.or();
            self.eat(")");
            return v;
        }
        match self.t.get(self.i).cloned() {
            Some(Tok::Num(n)) => {
                self.i += 1;
                Val::Num(n)
            }
            Some(Tok::Str(s)) => {
                self.i += 1;
                Val::Str(s)
            }
            Some(Tok::Id(id)) => {
                self.i += 1;
                if id.eq_ignore_ascii_case("true") {
                    Val::Bool(true)
                } else if id.eq_ignore_ascii_case("false") {
                    Val::Bool(false)
                } else {
                    self.params.get(&id).cloned().unwrap_or(Val::Bool(false))
                }
            }
            _ => {
                self.i += 1;
                Val::Bool(false)
            }
        }
    }
}

fn eq(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Str(x), Val::Str(y)) => x == y,
        (Val::Str(x), other) | (other, Val::Str(x)) => x.eq_ignore_ascii_case(&other.text()),
        _ => (a.num() - b.num()).abs() < 1e-9,
    }
}

/// Evaluate a condition or value expression.
pub fn eval(src: &str, params: &Params) -> Val {
    let mut p = P { t: lex(src), i: 0, params };
    p.or()
}

/// Run assignments such as `Epi1=true` or `count+=1` (separated by `;` or `,`).
pub fn assign(src: &str, params: &mut Params) {
    for part in src.split([';', ',']) {
        let t = lex(part);
        if let (Some(Tok::Id(name)), Some(Tok::Op(op))) = (t.first(), t.get(1)) {
            if *op == "=" || *op == "+=" || *op == "-=" {
                let rest = P { t: t[2..].to_vec(), i: 0, params }.or();
                let old = params.get(name).cloned();
                let v = match (*op, old) {
                    ("+=", Some(Val::Str(s))) => Val::Str(s + &rest.text()),
                    ("+=", Some(o)) => Val::Num(o.num() + rest.num()),
                    ("-=", Some(o)) => Val::Num(o.num() - rest.num()),
                    ("=", Some(Val::Num(_))) if !matches!(rest, Val::Str(_)) => Val::Num(rest.num()),
                    _ => rest,
                };
                params.insert(name.clone(), v);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn basics() {
        let mut p = Params::new();
        assign("Epi1=true", &mut p);
        assert!(eval("Epi1==true", &p).truthy());
        assert!(eval("Epi1", &p).truthy());
        assert!(!eval("Epi2", &p).truthy());
        assign("n=2", &mut p);
        assign("n+=3", &mut p);
        assert_eq!(eval("n", &p), Val::Num(5.0));
        assert!(eval("n >= 5 && !Epi2", &p).truthy());
        assign("name=\"空午\"", &mut p);
        assert!(eval("name == \"空午\"", &p).truthy());
    }

    #[test]
    fn names_that_start_with_a_digit() {
        let mut p = Params::new();
        p.insert("102_Card_302".into(), Val::Bool(false));
        p.insert("102_Card_304".into(), Val::Bool(false));
        assert!(!eval("102_Card_302", &p).truthy());
        assert!(!eval("102_Card_302 && 102_Card_304", &p).truthy());
        assign("102_Card_302 = true", &mut p);
        assert!(eval("102_Card_302", &p).truthy());
        assert!(!eval("102_Card_302 && 102_Card_304", &p).truthy());
        assert_eq!(eval("1.5+2*3", &p), Val::Num(7.5));
        assert_eq!(eval("4-1", &p), Val::Num(3.0));
        assert_eq!(eval("-.5", &p), Val::Num(-0.5));
    }
}
