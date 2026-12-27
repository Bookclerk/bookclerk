//! Money in a currency's own minor units, and what an offer says beyond its
//! price: the regular price of a sale, when it ends, and the price in
//! credits.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// ISO 4217 currencies with no minor unit: one yen is one minor unit.
const NO_MINOR_UNIT: &[&str] = &[
    "BIF", "CLP", "DJF", "GNF", "ISK", "JPY", "KMF", "KRW", "PYG", "RWF", "UGX", "VND", "VUV",
    "XAF", "XOF", "XPF",
];

/// ISO 4217 currencies whose minor unit is a thousandth.
const THOUSANDTHS: &[&str] = &["BHD", "IQD", "JOD", "KWD", "LYD", "OMR", "TND"];

/// Largest price kept, in minor units. A larger one is a store's mistake.
const MAX_MINOR_UNITS: f64 = 1e12;

/// Most credits an offer may ask for. A larger number is a store's mistake.
const MAX_CREDITS: i64 = 1_000;

/// How many decimals `currency` has: 2 for most, 0 for the yen, 3 for a few
/// dinars. An unknown code counts as 2.
///
/// # Arguments
///
/// * `currency` - ISO 4217 code, in any case.
#[must_use]
pub fn minor_digits(currency: &str) -> u32 {
    let code = currency.trim();
    let is = |known: &&str| known.eq_ignore_ascii_case(code);
    if NO_MINOR_UNIT.iter().any(is) {
        0
    } else if THOUSANDTHS.iter().any(is) {
        3
    } else {
        2
    }
}

/// A decimal amount in whole minor units of `currency`: `14.95` USD is 1495,
/// `600.0` JPY is 600.
///
/// # Arguments
///
/// * `amount` - The amount in major units, as a store's JSON number.
/// * `currency` - ISO 4217 code.
///
/// # Returns
///
/// The minor units, never negative; `None` when the amount is not finite or
/// is implausibly large.
#[must_use]
pub fn to_minor_units(amount: f64, currency: &str) -> Option<i64> {
    let scaled = (amount * f64::from(10_u32.pow(minor_digits(currency)))).round();
    if !scaled.is_finite() || scaled > MAX_MINOR_UNITS {
        return None;
    }
    // Finite, whole and at most 1e12, so the cast is exact.
    #[allow(clippy::cast_possible_truncation)]
    let minor = scaled.max(0.0) as i64;
    Some(minor)
}

/// A price as a label: `$14.95`, `£9.99`, `¥600`, `12.00 CAD`, or `FREE` at
/// zero or less.
///
/// # Arguments
///
/// * `minor` - The price in minor units of `currency`.
/// * `currency` - ISO 4217 code; empty reads as USD.
#[must_use]
pub fn money_label(minor: i64, currency: &str) -> String {
    if minor <= 0 {
        return String::from("FREE");
    }
    let code = currency.trim().to_ascii_uppercase();
    let digits = minor_digits(&code);
    let amount = if digits == 0 {
        minor.to_string()
    } else {
        let unit = 10_i64.pow(digits);
        let width = usize::try_from(digits).unwrap_or(2);
        format!("{}.{:0width$}", minor / unit, minor % unit)
    };
    match code.as_str() {
        "USD" | "" => format!("${amount}"),
        "GBP" => format!("£{amount}"),
        "EUR" => format!("€{amount}"),
        "JPY" => format!("¥{amount}"),
        _ => format!("{amount} {code}"),
    }
}

/// Whether a store sells an edition for its membership credits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CreditSale {
    /// The store did not say, or has no credits.
    #[default]
    Unknown,
    /// The edition can be bought with credits.
    Accepted,
    /// The store has credits, but does not take them for this edition.
    Refused,
}

impl CreditSale {
    /// The stored and API name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Accepted => "accepted",
            Self::Refused => "refused",
        }
    }

    /// Parses [`Self::as_str`] text; anything else is [`Self::Unknown`].
    #[must_use]
    pub fn parse(text: &str) -> Self {
        match text {
            "accepted" => Self::Accepted,
            "refused" => Self::Refused,
            _ => Self::Unknown,
        }
    }
}

/// What an offer says beyond its price.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferTerms {
    /// What the price is reduced from while a sale open to everyone runs, in
    /// minor units; `None` when the price is the usual one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regular_price_cents: Option<i64>,
    /// The store's text for the regular price (`$29.99`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regular_price_label: Option<String>,
    /// When the sale ends, when the store says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sale_ends_at: Option<DateTime<Utc>>,
    /// Whole credits the store takes for the edition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit_price: Option<i64>,
    /// Whether the store takes credits for the edition.
    #[serde(default)]
    pub credit_sale: CreditSale,
}

impl OfferTerms {
    /// The terms as they can be trusted, next to the price they go with.
    ///
    /// A store's answer is untrusted, so what makes no sense is left out: a
    /// regular price that is not above `price_cents`, a sale end without a
    /// sale, and a credit price that is not between 1 and 1,000 or that comes
    /// with a refusal. A credit price means credits are accepted.
    ///
    /// # Arguments
    ///
    /// * `price_cents` - What someone without an account pays, when known.
    #[must_use]
    pub fn checked(mut self, price_cents: Option<i64>) -> Self {
        let on_sale = self
            .regular_price_cents
            .zip(price_cents)
            .is_some_and(|(regular, price)| regular > price);
        if !on_sale {
            self.regular_price_cents = None;
            self.regular_price_label = None;
            self.sale_ends_at = None;
        }
        self.credit_price = self
            .credit_price
            .filter(|credits| (1..=MAX_CREDITS).contains(credits))
            .filter(|_| self.credit_sale != CreditSale::Refused);
        if self.credit_price.is_some() {
            self.credit_sale = CreditSale::Accepted;
        }
        self
    }

    /// Whether the terms say anything about credits.
    #[must_use]
    pub fn names_credits(&self) -> bool {
        self.credit_price.is_some() || self.credit_sale != CreditSale::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yen_has_no_cents_and_dinars_have_three_decimals() {
        assert_eq!(to_minor_units(600.0, "JPY"), Some(600));
        assert_eq!(to_minor_units(14.95, "usd"), Some(1495));
        assert_eq!(to_minor_units(25.219_999_313_354_492, "USD"), Some(2522));
        assert_eq!(to_minor_units(1.234, "KWD"), Some(1234));
        assert_eq!(to_minor_units(-3.0, "USD"), Some(0));
        assert_eq!(to_minor_units(f64::NAN, "USD"), None);
        assert_eq!(to_minor_units(1e300, "USD"), None);
    }

    #[test]
    fn labels_follow_the_currency() {
        assert_eq!(money_label(1495, "USD"), "$14.95");
        assert_eq!(money_label(905, "gbp"), "£9.05");
        assert_eq!(money_label(600, "JPY"), "¥600");
        assert_eq!(money_label(1200, "CAD"), "12.00 CAD");
        assert_eq!(money_label(1234, "KWD"), "1.234 KWD");
        assert_eq!(money_label(0, "EUR"), "FREE");
    }

    #[test]
    fn terms_that_make_no_sense_are_left_out() {
        let ends = DateTime::<Utc>::from_timestamp(1_800_000_000, 0);
        let sale = OfferTerms {
            regular_price_cents: Some(2999),
            regular_price_label: Some("$29.99".into()),
            sale_ends_at: ends,
            credit_price: Some(1),
            credit_sale: CreditSale::Unknown,
        };
        let kept = sale.clone().checked(Some(499));
        assert_eq!(kept.regular_price_cents, Some(2999));
        assert_eq!(kept.sale_ends_at, ends);
        assert_eq!(kept.credit_sale, CreditSale::Accepted);

        for price in [Some(2999), Some(3500), None] {
            let plain = sale.clone().checked(price);
            assert_eq!(plain.regular_price_cents, None, "{price:?}");
            assert_eq!(plain.regular_price_label, None);
            assert_eq!(plain.sale_ends_at, None);
        }
        for credits in [0, -1, 1_001] {
            let terms = OfferTerms {
                credit_price: Some(credits),
                ..OfferTerms::default()
            };
            assert!(!terms.checked(None).names_credits(), "{credits}");
        }
        let refused = OfferTerms {
            credit_price: Some(1),
            credit_sale: CreditSale::Refused,
            ..OfferTerms::default()
        }
        .checked(None);
        assert_eq!(refused.credit_price, None);
        assert!(refused.names_credits());
    }

    #[test]
    fn credit_sale_reads_back_its_own_text() {
        for sale in [
            CreditSale::Unknown,
            CreditSale::Accepted,
            CreditSale::Refused,
        ] {
            assert_eq!(CreditSale::parse(sale.as_str()), sale);
        }
        assert_eq!(CreditSale::parse("later"), CreditSale::Unknown);
    }
}
