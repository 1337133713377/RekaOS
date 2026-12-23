//! A small calculator, for the launcher.

/// The result of a calculation, as text. `None` if this is not one: a number alone, or
/// anything else.
///
/// Numbers take a point or a comma, and `%` divides by one hundred.
pub fn evaluate(text: &str) -> Option<String> {
    let mut parser = Parser { chars: text.chars().collect(), at: 0, operations: 0, depth: 0 };
    let value = parser.sum()?;
    parser.skip_spaces();
    let complete = parser.at == parser.chars.len() && parser.operations > 0;
    (complete && value.is_finite()).then(|| format(value, text.contains(',')))
}

/// Without the noise of binary numbers: 0.1 + 0.2 is 0.3.
fn format(value: f64, comma: bool) -> String {
    if value != 0.0 && !(1e-6..1e15).contains(&value.abs()) {
        return format!("{value:e}");
    }
    // Twelve significant digits.
    let whole = if value == 0.0 { 1 } else { value.abs().log10().floor() as i32 + 1 };
    let decimals = (12 - whole.max(1)).max(0) as usize;
    let mut text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
    }
    if text == "-0" {
        text.remove(0);
    }
    if comma {
        text = text.replace('.', ",");
    }
    text
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    operations: u32,
    depth: u32,
}

impl Parser {
    fn skip_spaces(&mut self) {
        while self.chars.get(self.at).is_some_and(|c| c.is_whitespace()) {
            self.at += 1;
        }
    }

    /// The next sign, if it is one of these.
    fn take(&mut self, signs: &[char]) -> Option<char> {
        self.skip_spaces();
        let c = *self.chars.get(self.at).filter(|c| signs.contains(c))?;
        self.at += 1;
        Some(c)
    }

    fn sum(&mut self) -> Option<f64> {
        let mut value = self.product()?;
        while let Some(sign) = self.take(&['+', '-', '−']) {
            let other = self.product()?;
            self.operations += 1;
            value = if sign == '+' { value + other } else { value - other };
        }
        Some(value)
    }

    fn product(&mut self) -> Option<f64> {
        let mut value = self.signed()?;
        while let Some(sign) = self.take(&['*', '×', '/', '÷', ':']) {
            let other = self.signed()?;
            self.operations += 1;
            value = if matches!(sign, '*' | '×') { value * other } else { value / other };
        }
        Some(value)
    }

    fn signed(&mut self) -> Option<f64> {
        // Too many of them would exhaust the stack.
        self.depth += 1;
        let value = if self.depth > 100 {
            None
        } else if self.take(&['-', '−']).is_some() {
            self.signed().map(|value| -value)
        } else {
            self.power()
        };
        self.depth -= 1;
        value
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.value()?;
        if self.take(&['^']).is_none() {
            return Some(base);
        }
        // From right to left, and before the sign on the left: -2^2 is -4.
        let exponent = self.signed()?;
        self.operations += 1;
        Some(base.powf(exponent))
    }

    fn value(&mut self) -> Option<f64> {
        let mut value = if self.take(&['(']).is_some() {
            let value = self.sum()?;
            self.take(&[')'])?;
            value
        } else {
            self.number()?
        };
        while self.take(&['%']).is_some() {
            self.operations += 1;
            value /= 100.0;
        }
        Some(value)
    }

    fn number(&mut self) -> Option<f64> {
        self.skip_spaces();
        let part = |c: &&char| c.is_ascii_digit() || matches!(c, '.' | ',');
        let digits: String = self.chars[self.at..].iter().take_while(part).collect();
        self.at += digits.len();
        digits.replace(',', ".").parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn calculations() {
        for (text, result) in [
            ("1+1", "2"),
            ("0.1 + 0.2", "0.3"),
            ("2 + 3 * 4", "14"),
            ("(2 + 3) * 4", "20"),
            ("7 / 2", "3.5"),
            ("7,5 * 2,5", "18,75"),
            ("10 / 3", "3.33333333333"),
            ("200 * 15%", "30"),
            ("20%", "0.2"),
            ("2 ^ 3 ^ 2", "512"),
            ("-2^2", "-4"),
            ("2 * -3", "-6"),
            ("10 - 4 - 3", "3"),
            ("1 - 1", "0"),
            ("0 * -1", "0"),
            ("12 × 3 ÷ 4", "9"),
            ("1920 * 1080", "2073600"),
            ("2^64", "1.8446744073709552e19"),
            ("999999999999 + 1", "1000000000000"),
        ] {
            assert_eq!(evaluate(text).as_deref(), Some(result), "{text}");
        }
    }

    #[test]
    fn other_texts() {
        for text in [
            "",
            "42",
            "-5",
            "(3)",
            "1 +",
            "+ 1",
            "1 2",
            "a + b",
            "1 / 0",
            "(1 + 2",
            "1 + 2)",
            "7-zip",
            "1..2 + 1",
            "2024-01-02x",
            ")",
            "%",
            "3 %% %x",
        ] {
            assert_eq!(evaluate(text), None, "{text}");
        }
        assert_eq!(evaluate(&"(".repeat(100_000)), None);
        assert_eq!(evaluate(&"-".repeat(100_000)), None);
    }

    proptest! {
        #[test]
        fn never_fails(text in "[-0-9+*/^%()., ]{0,40}") {
            evaluate(&text);
        }

        #[test]
        fn integers_are_exact(a in -100_000i64..100_000, b in -100_000i64..100_000) {
            prop_assert_eq!(evaluate(&format!("{a} + {b}")), Some((a + b).to_string()));
            prop_assert_eq!(evaluate(&format!("{a} * {b}")), Some((a * b).to_string()));
        }
    }
}
