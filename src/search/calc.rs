//! Small recursive-descent calculator: + - * / ^ ** %, parentheses, unary minus, constants,
//! functions, percentages ("20% of 150", "100 + 10%") and thousands separators.

use std::f64::consts::{E, PI, TAU};

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Id(String),
    Op(char),
}

fn tokenize(input: &str) -> Option<Vec<Tok>> {
    let c: Vec<char> = input.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch.is_ascii_digit() || ch == '.' {
            let mut text = String::new();
            let mut j = i;
            while j < c.len() {
                if c[j].is_ascii_digit() || c[j] == '.' {
                    text.push(c[j]);
                } else if !(c[j] == ',' && c[j + 1..].iter().take_while(|d| d.is_ascii_digit()).count() == 3) {
                    // A comma is a thousands separator only when exactly three digits follow it.
                    break;
                }
                j += 1;
            }
            out.push(Tok::Num(text.parse().ok()?));
            i = j;
        } else if ch.is_ascii_alphabetic() {
            let mut j = i;
            while j < c.len() && c[j].is_ascii_alphanumeric() {
                j += 1;
            }
            out.push(Tok::Id(c[i..j].iter().collect::<String>().to_ascii_lowercase()));
            i = j;
        } else if ch == '*' && c.get(i + 1) == Some(&'*') {
            out.push(Tok::Op('^'));
            i += 2;
        } else {
            let op = match ch {
                '×' => '*',
                '÷' => '/',
                '−' => '-',
                '+' | '-' | '*' | '/' | '^' | '%' | '(' | ')' | ',' => ch,
                _ => return None,
            };
            out.push(Tok::Op(op));
            i += 1;
        }
    }
    Some(out)
}

struct Parser {
    t: Vec<Tok>,
    pos: usize,
    percent: bool,
    depth: u32,
}

impl Parser {
    fn is(&self, op: char) -> bool {
        self.t.get(self.pos) == Some(&Tok::Op(op))
    }

    fn eat(&mut self, op: char) -> bool {
        let hit = self.is(op);
        if hit {
            self.pos += 1;
        }
        hit
    }

    fn expression(&mut self) -> Option<f64> {
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let mut left = self.term()?;
        loop {
            let sign = if self.eat('+') {
                1.0
            } else if self.eat('-') {
                -1.0
            } else {
                break;
            };
            let right = self.term()?;
            // "100 + 10%" means 100 + 10% of 100.
            left += sign * if self.percent { left * right } else { right };
        }
        self.depth -= 1;
        Some(left)
    }

    fn term(&mut self) -> Option<f64> {
        let mut left = self.unary()?;
        loop {
            if self.eat('*') {
                left *= self.unary()?;
            } else if self.eat('/') {
                left /= self.unary()?;
            } else if self.is('%') && self.starts_operand(self.pos + 1) {
                self.pos += 1;
                left %= self.unary()?;
            } else {
                return Some(left);
            }
        }
    }

    fn starts_operand(&self, at: usize) -> bool {
        matches!(self.t.get(at), Some(Tok::Num(_) | Tok::Id(_) | Tok::Op('(' | '-')))
    }

    // Exponent binds tighter than unary minus (-3^2 = -9) and is right associative.
    fn unary(&mut self) -> Option<f64> {
        self.percent = false;
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let v = if self.eat('-') {
            -self.unary()?
        } else if self.eat('+') {
            self.unary()?
        } else {
            let base = self.postfix()?;
            if self.eat('^') {
                base.powf(self.unary()?)
            } else {
                base
            }
        };
        self.depth -= 1;
        Some(v)
    }

    fn postfix(&mut self) -> Option<f64> {
        let mut v = self.primary()?;
        while self.is('%') && !self.starts_operand(self.pos + 1) {
            self.pos += 1;
            v /= 100.0;
            self.percent = true;
        }
        Some(v)
    }

    fn primary(&mut self) -> Option<f64> {
        let tok = self.t.get(self.pos)?.clone();
        self.pos += 1;
        match tok {
            Tok::Num(v) => Some(v),
            Tok::Id(name) => match name.as_str() {
                "pi" => Some(PI),
                "e" => Some(E),
                "tau" => Some(TAU),
                _ => {
                    if !self.eat('(') {
                        return None;
                    }
                    let mut args = Vec::new();
                    if !self.is(')') {
                        loop {
                            args.push(self.expression()?);
                            if !self.eat(',') {
                                break;
                            }
                        }
                    }
                    if !self.eat(')') {
                        return None;
                    }
                    call(&name, &args)
                }
            },
            Tok::Op('(') => {
                let v = self.expression()?;
                self.eat(')').then_some(v)
            }
            _ => None,
        }
    }
}

fn call(name: &str, a: &[f64]) -> Option<f64> {
    let one = || (a.len() == 1).then(|| a[0]);
    Some(match name {
        "sqrt" => one()?.sqrt(),
        "cbrt" => one()?.cbrt(),
        "abs" => one()?.abs(),
        "sin" => one()?.sin(),
        "cos" => one()?.cos(),
        "tan" => one()?.tan(),
        "asin" => one()?.asin(),
        "acos" => one()?.acos(),
        "atan" => one()?.atan(),
        "ln" => one()?.ln(),
        "log" => one()?.log10(),
        "log2" => one()?.log2(),
        "exp" => one()?.exp(),
        "round" => one()?.round(),
        "floor" => one()?.floor(),
        "ceil" => one()?.ceil(),
        "min" => a.iter().copied().reduce(f64::min)?,
        "max" => a.iter().copied().reduce(f64::max)?,
        "pow" => (a.len() == 2).then(|| a[0].powf(a[1]))?,
        "fact" => {
            let n = one()?;
            if !(0.0..=170.0).contains(&n) || n.fract() != 0.0 {
                return None;
            }
            (2..=n as u32).map(f64::from).product()
        }
        _ => return None,
    })
}

/// Rewrites "20% of 150" into "(20/100)*150".
fn rewrite_percent_of(expr: &str) -> String {
    let lower = expr.to_ascii_lowercase();
    let mut out = String::new();
    let mut rest = lower.as_str();
    while let Some(p) = rest.find('%') {
        let after = rest[p + 1..].trim_start();
        let head = rest[..p].trim_end();
        let start = head
            .rfind(|c: char| !(c.is_ascii_digit() || c == '.'))
            .map_or(0, |i| i + head[i..].chars().next().map_or(1, char::len_utf8));
        if start < head.len() && after.starts_with("of ") {
            out.push_str(&head[..start]);
            out.push_str(&format!("({}/100)*", &head[start..]));
            rest = &after[3..];
        } else {
            out.push_str(&rest[..p + 1]);
            rest = &rest[p + 1..];
        }
    }
    out.push_str(rest);
    out
}

pub fn evaluate(expression: &str) -> Option<f64> {
    let expr = expression.trim();
    if expr.is_empty() || expr.len() > 300 {
        return None;
    }
    let tokens = tokenize(&rewrite_percent_of(expr))?;
    if tokens.is_empty() {
        return None;
    }
    let mut p = Parser { t: tokens, pos: 0, percent: false, depth: 0 };
    let v = p.expression()?;
    (p.pos == p.t.len() && v.is_finite()).then_some(v)
}

/// Up to 12 significant digits, no trailing zeros.
pub fn format_number(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let mag = v.abs().log10().floor() as i32;
    if !(-7..15).contains(&mag) {
        return format!("{v:e}");
    }
    let decimals = (11 - mag).max(0) as usize;
    let s = format!("{v:.decimals$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// True when the text looks like arithmetic rather than a search term.
pub fn looks_like_math(query: &str) -> bool {
    let q = query.trim().to_ascii_lowercase();
    let has_digit = q.chars().any(|c| c.is_ascii_digit());
    if !has_digit && !matches!(q.as_str(), "pi" | "tau") {
        return false;
    }
    let numeric = q.chars().all(|c| c.is_ascii_digit() || c.is_whitespace() || "+-*/().,^%×÷−".contains(c));
    if numeric {
        return q.chars().any(|c| "+-*/^%×÷−(".contains(c));
    }
    const WORDS: [&str; 17] = [
        "sqrt", "cbrt", "abs", "sin", "cos", "tan", "ln", "log", "exp", "round", "floor", "ceil", "min", "max",
        "pow", "fact", "pi",
    ];
    (WORDS.iter().any(|w| q.contains(&format!("{w}(")) ) || q.contains("pi") || q.contains("% of "))
        && evaluate(&q).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(s: &str) -> String {
        evaluate(s).map(format_number).unwrap_or_else(|| "err".into())
    }

    #[test]
    fn arithmetic() {
        assert_eq!(eval("(5+3)*2"), "16");
        assert_eq!(eval("sqrt(16)"), "4");
        assert_eq!(eval("20% of 150"), "30");
        assert_eq!(eval("100 + 10%"), "110");
        assert_eq!(eval("-3^2"), "-9");
        assert_eq!(eval("2^3^2"), "512");
        assert_eq!(eval("1,000 * 3"), "3000");
        assert_eq!(eval("max(1,5,3)"), "5");
        assert_eq!(eval("pow(2, 10)"), "1024");
        assert_eq!(eval("0.1+0.2"), "0.3");
        assert_eq!(eval("10 % 3"), "1");
        assert_eq!(eval("1/0"), "err");
        assert_eq!(eval("2+"), "err");
        assert_eq!(eval("process.exit()"), "err");
        assert_eq!(eval(&"(".repeat(200)), "err");
    }

    #[test]
    fn detects_math() {
        assert!(looks_like_math("2+2"));
        assert!(looks_like_math("sqrt(9)"));
        assert!(looks_like_math("20% of 50"));
        assert!(!looks_like_math("2024"));
        assert!(!looks_like_math("windows 11"));
        assert!(!looks_like_math("pinterest 2"));
    }
}
