use rust_decimal::Decimal;

/// Currency used to value the collection (`COLLECTION_CURRENCY`).
/// USD uses Scryfall's TCGplayer prices, EUR its Cardmarket prices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Currency {
    Usd,
    Eur,
}

impl Currency {
    /// Read `COLLECTION_CURRENCY` (default USD).
    pub fn from_env() -> Result<Self, String> {
        let raw = std::env::var("COLLECTION_CURRENCY").unwrap_or_default();
        Self::parse(&raw)
            .ok_or_else(|| format!("COLLECTION_CURRENCY must be USD or EUR, got \"{}\"", raw.trim()))
    }

    /// Parse "USD"/"EUR" (case-insensitive); empty means the default, USD.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "" | "USD" => Some(Currency::Usd),
            "EUR" => Some(Currency::Eur),
            _ => None,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Currency::Usd => "USD",
            Currency::Eur => "EUR",
        }
    }

    pub fn symbol(&self) -> &'static str {
        match self {
            Currency::Usd => "$",
            Currency::Eur => "\u{20ac}",
        }
    }

    /// `price_history` columns for (non-foil, foil) prices. These are fixed
    /// identifiers, never user input, so they are safe to put into SQL text.
    pub fn price_columns(&self) -> (&'static str, &'static str) {
        match self {
            Currency::Usd => ("price_usd", "price_usd_foil"),
            Currency::Eur => ("price_eur", "price_eur_foil"),
        }
    }

    /// Format an amount like "$12.50", "-€3.00".
    pub fn format(&self, v: Decimal) -> String {
        if v.is_sign_negative() && !v.is_zero() {
            format!("-{}{:.2}", self.symbol(), v.abs())
        } else {
            format!("{}{:.2}", self.symbol(), v.abs())
        }
    }

    pub fn format_opt(&self, v: Option<Decimal>) -> String {
        v.map(|v| self.format(v)).unwrap_or_else(|| "\u{2014}".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats() {
        assert_eq!(Currency::parse(""), Some(Currency::Usd));
        assert_eq!(Currency::parse(" eur "), Some(Currency::Eur));
        assert_eq!(Currency::parse("GBP"), None);
        assert_eq!(Currency::Usd.format(Decimal::new(1250, 2)), "$12.50");
        assert_eq!(Currency::Eur.format(Decimal::new(-3, 0)), "-\u{20ac}3.00");
        assert_eq!(Currency::Eur.format_opt(None), "\u{2014}");
    }
}
