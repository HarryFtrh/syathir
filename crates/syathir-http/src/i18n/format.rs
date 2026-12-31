fn locale_separators(locale: &str) -> (char, char) {
    let primary = locale
        .trim()
        .to_ascii_lowercase()
        .split(['-', '_'])
        .next()
        .unwrap_or("en")
        .to_string();

    match primary.as_str() {
        "id" | "de" | "nl" | "it" | "es" | "pt" | "tr" | "vi" | "da" | "no" | "nb" => ('.', ','),
        "fr" | "ru" | "pl" | "sv" | "fi" | "cs" => (' ', ','),
        _ => (',', '.'),
    }
}

fn group_digits(digits: &str, sep: char) -> String {
    let len = digits.len();
    if len <= 3 {
        return digits.to_string();
    }
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

pub fn format_int(locale: &str, value: i64) -> String {
    let (thousands, _) = locale_separators(locale);
    let neg = value < 0;
    let abs_str = value.unsigned_abs().to_string();
    let grouped = group_digits(&abs_str, thousands);
    if neg {
        format!("-{grouped}")
    } else {
        grouped
    }
}

pub fn format_number(locale: &str, value: f64, decimals: usize) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-Infinity".to_string()
        } else {
            "Infinity".to_string()
        };
    }
    let decimals = decimals.min(18);
    let (thousands, decimal) = locale_separators(locale);
    let neg = value.is_sign_negative() && value != 0.0;
    let formatted = format!("{:.*}", decimals, value.abs());
    let (int_part, frac_part) = match formatted.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (formatted.as_str(), None),
    };
    let grouped = group_digits(int_part, thousands);
    let sign = if neg { "-" } else { "" };
    match frac_part {
        Some(f) if decimals > 0 => format!("{sign}{grouped}{decimal}{f}"),
        _ => format!("{sign}{grouped}"),
    }
}

/// `CurrencySpec` type for format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrencySpec {
    pub symbol: String,
    pub decimals: usize,
    pub space_after_symbol: bool,
}

impl CurrencySpec {
    pub fn new(symbol: impl Into<String>, decimals: usize, space_after_symbol: bool) -> Self {
        Self {
            symbol: symbol.into(),
            decimals,
            space_after_symbol,
        }
    }
}

pub fn format_currency_with(locale: &str, amount: f64, spec: &CurrencySpec) -> String {
    let neg = amount.is_sign_negative() && amount != 0.0;
    let num = format_number(locale, amount.abs(), spec.decimals);
    let sign = if neg { "-" } else { "" };
    if spec.space_after_symbol {
        format!("{sign}{} {num}", spec.symbol)
    } else {
        format!("{sign}{}{num}", spec.symbol)
    }
}

pub fn format_currency(locale: &str, amount: f64, currency: &str) -> String {
    let code = currency.trim().to_ascii_uppercase();
    let (symbol, decimals, space) = match code.as_str() {
        "IDR" => ("Rp", 0, true),
        "JPY" | "KRW" | "VND" => (
            match code.as_str() {
                "JPY" => "¥",
                "KRW" => "₩",
                _ => "₫",
            },
            0,
            false,
        ),
        "USD" => ("$", 2, false),
        "EUR" => ("€", 2, false),
        "GBP" => ("£", 2, false),
        "MYR" => ("RM", 2, true),
        _ => (code.as_str(), 2, true),
    };
    let spec = CurrencySpec::new(symbol, decimals, space);
    format_currency_with(locale, amount, &spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_integers_and_numbers_per_locale() {
        assert_eq!(format_int("id", 1_250_000), "1.250.000");
        assert_eq!(format_int("en-US", 1_250_000), "1,250,000");
        assert_eq!(format_int("id", -42_500), "-42.500");
        assert_eq!(format_number("id", 1_250_000.5, 2), "1.250.000,50");
        assert_eq!(format_number("en", 1_250_000.5, 2), "1,250,000.50");
        assert_eq!(format_number("fr", 12345.67, 2), "12 345,67");
    }

    #[test]
    fn formats_currencies_per_locale() {
        assert_eq!(format_currency("id", 1_500_000.0, "IDR"), "Rp 1.500.000");
        assert_eq!(format_currency("id", -75_000.0, "IDR"), "-Rp 75.000");
        assert_eq!(format_currency("en", 1_250.5, "USD"), "$1,250.50");
        assert_eq!(format_currency("de", 99.9, "EUR"), "€99,90");
        assert_eq!(format_currency("ja", 5_000.0, "JPY"), "¥5,000");
        assert_eq!(format_currency("en", 120.0, "SGD"), "SGD 120.00");
    }
}
