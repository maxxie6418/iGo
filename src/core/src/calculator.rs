//! A small arithmetic grammar for the default search field. No scripting or IO.
type Value = Result<f64, &'static str>;
const INVALID: &str = "请输入完整算式";
const RANGE: &str = "超出计算范围";

fn checked(x: f64) -> Value {
    if x.is_finite() && x.abs() < 9_007_199_254_740_992. {
        Ok(x)
    } else {
        Err(RANGE)
    }
}

struct Parser<'a> {
    rest: &'a str,
    operation: bool,
}
impl Parser<'_> {
    fn eat(&mut self, token: &str) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(rest) = self.rest.strip_prefix(token) {
            self.rest = rest;
            true
        } else {
            false
        }
    }
    // Unary signs bind less tightly than powers. Powers associate to the right.
    fn expression(&mut self, min: u8, depth: u8) -> Value {
        if depth >= 32 {
            return Err(RANGE);
        }
        let mut value = if self.eat("-") {
            -self.expression(3, depth + 1)?
        } else if self.eat("+") {
            self.expression(3, depth + 1)?
        } else if self.eat("sqrt") || self.eat("√") {
            self.operation = true;
            let n = self.expression(4, depth + 1)?;
            if n < 0. {
                return Err("负数不能开平方");
            }
            n.sqrt()
        } else if self.eat("(") {
            let n = self.expression(1, depth + 1)?;
            if !self.eat(")") {
                return Err(INVALID);
            }
            n
        } else {
            let len = self
                .rest
                .bytes()
                .take_while(|b| b.is_ascii_digit() || *b == b'.')
                .count();
            let (number, rest) = self.rest.split_at(len);
            self.rest = rest;
            checked(number.parse().map_err(|_| INVALID)?)?
        };
        if self.eat("%") {
            self.operation = true;
            value /= 100.
        }
        loop {
            self.rest = self.rest.trim_start();
            let op = self.rest.as_bytes().first().copied();
            let power = match op {
                Some(b'+' | b'-') => 1,
                Some(b'*' | b'/') => 2,
                Some(b'^') => 3,
                _ => break,
            };
            if power < min {
                break;
            }
            self.operation = true;
            self.rest = &self.rest[1..];
            let rhs = self.expression(if power == 3 { power } else { power + 1 }, depth + 1)?;
            value = checked(match op {
                Some(b'+') => value + rhs,
                Some(b'-') => value - rhs,
                Some(b'*') => value * rhs,
                Some(b'/') if rhs == 0. => return Err("除数不能为零"),
                Some(b'/') => value / rhs,
                _ => value.powf(rhs),
            })?;
        }
        Ok(value)
    }
}

fn date(text: &str) -> bool {
    for sep in ['-', '/'] {
        let mut pieces = text.split(sep);
        if let (Some(y), Some(m), Some(d), None) =
            (pieces.next(), pieces.next(), pieces.next(), pieces.next())
            && y.len() == 4
            && y.bytes().all(|b| b.is_ascii_digit())
            && matches!(m.parse::<u8>(), Ok(1..=12))
            && matches!(d.parse::<u8>(), Ok(1..=31))
        {
            return true;
        }
    }
    false
}

/// None leaves normal app/file matching in charge.
pub fn calculate(query: &str) -> Option<Result<String, &'static str>> {
    if query.len() > 768 {
        return None;
    }
    let normalized: String = query
        .trim()
        .chars()
        .map(|ch| match ch {
            '！'..='～' => char::from_u32(ch as u32 - 0xfee0).unwrap(),
            '×' | '·' => '*',
            '÷' => '/',
            '−' => '-',
            other => other,
        })
        .collect::<String>()
        .to_ascii_lowercase();
    let forced = normalized.starts_with('=');
    let text = normalized.strip_prefix('=').unwrap_or(&normalized).trim();
    if !forced
        && (date(text)
            || !text.contains(['+', '-', '*', '/', '%', '^', '√']) && !text.starts_with("sqrt"))
    {
        return None;
    }
    let mut p = Parser {
        rest: text,
        operation: false,
    };
    let result = p.expression(1, 0);
    if !forced && (!p.operation || !p.rest.trim().is_empty() || result == Err(INVALID)) {
        return None;
    }
    if !p.rest.trim().is_empty() {
        return Some(Err(INVALID));
    }
    Some(result.map(|n| {
        if n == 0. {
            return "0".to_owned();
        }
        if n.abs() < 1e-10 {
            return n.to_string();
        }
        format!("{n:.10}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn precedence_percent_and_formatting() {
        for (s, expected) in [
            ("1+2*3", "7"),
            ("（１００＋２０）×０．８", "96"),
            ("200*15%", "30"),
            ("10÷3", "3.3333333333"),
            ("0.1+0.2", "0.3"),
            ("-2^2", "-4"),
            ("2^-3", "0.125"),
            ("2^3^2", "512"),
            ("sqrt(144)", "12"),
            ("√81", "9"),
            ("=42", "42"),
            ("=2026-12-30", "1984"),
            ("100/2", "50"),
        ] {
            assert_eq!(calculate(s), Some(Ok(expected.to_owned())), "{s}");
        }
    }
    #[test]
    fn avoids_search_terms_and_rejects_unsafe_input() {
        for s in [
            "",
            "-20",
            "123",
            "2026-12-30",
            "2026/1/1",
            "1+2.txt",
            "0.14.1-dev.22",
            "1+",
            "report-00",
            "/123",
            "1 2+3",
            "C:/1+2",
            "1+alert()",
        ] {
            assert_eq!(calculate(s), None, "{s}");
        }
        for s in ["=(", "1/0", "sqrt(-4)", "=1+2x", "2^10000"] {
            assert!(calculate(s).unwrap().is_err(), "{s}");
        }
        assert!(
            calculate(&format!("={}1", "(".repeat(100)))
                .unwrap()
                .is_err()
        );
    }
}
