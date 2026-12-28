//! What a title costs at Audible, read from a catalog product's `price`
//! object (the `price` response group).

use bookclerk_storefront::money::{money_label, to_minor_units};
use bookclerk_storefront::OfferTerms;
use serde_json::Value;

/// List, sale and member prices from the Audible catalog `price` object.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogPrice {
    /// ISO 4217 code from `list_price` / `lowest_price`, defaulting to USD.
    pub currency: String,
    /// What someone who is not a member pays, in minor units: the sale price
    /// while a sale runs, else the list price.
    pub list_cents: Option<i64>,
    /// Formatted list price (`$25.22`) when list cents are known.
    pub list_label: Option<String>,
    /// Member price in minor units when distinct from list.
    pub member_cents: Option<i64>,
    /// Formatted member price when member cents are known.
    pub member_label: Option<String>,
    /// The list price a sale lowers, and the price in credits.
    pub terms: OfferTerms,
}

/// Minor units and currency of one Audible price node (`base` and
/// `currency_code`): `600.0` JPY is 600 yen, `14.95` USD is 1495 cents.
fn audible_amount_node(node: &Value) -> Option<(i64, String)> {
    let amount = node.get("base")?.as_f64()?;
    let currency = node
        .get("currency_code")
        .and_then(Value::as_str)
        .unwrap_or("USD")
        .to_string();
    Some((to_minor_units(amount, &currency)?, currency))
}

/// Whole credits in the catalog's `credit_price` (`1.0`). A fraction, or
/// anything that is not a small positive number, counts as not stated.
fn audible_credit_price(price: &Value) -> Option<i64> {
    let credits = price.get("credit_price")?.as_f64()?;
    (1_u32..=100)
        .find(|whole| (f64::from(*whole) - credits).abs() < 1e-6)
        .map(i64::from)
}

/// Whether a `lowest_price` of this `type` is open to everyone. A `member`
/// price is not, and neither is one of a kind this plugin doesn't know.
fn lowest_is_public(kind: &str) -> bool {
    matches!(kind, "sale" | "list")
}

/// Reads a catalog `price` object: what everyone pays, what members pay when
/// that differs, the list price a sale lowers, and the price in credits.
///
/// # Arguments
///
/// * `price` - The `price` object of one catalog product.
///
/// # Returns
///
/// `None` when the object states no readable price.
#[must_use]
pub fn parse_catalog_price(price: &Value) -> Option<CatalogPrice> {
    let list = price.get("list_price").and_then(audible_amount_node);
    let lowest = price.get("lowest_price").and_then(|node| {
        let (cents, currency) = audible_amount_node(node)?;
        let kind = node
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        Some((cents, currency, kind))
    });
    let terms = OfferTerms {
        credit_price: audible_credit_price(price),
        ..OfferTerms::default()
    };
    let label = |cents: i64, currency: &str| Some(money_label(cents, currency));

    let (list_cents, currency) = match (list, &lowest) {
        (Some((cents, currency)), _) => (cents, currency),
        // With no list price, the lowest is all there is to go by.
        (None, Some((cents, currency, kind))) if kind.starts_with("member") || kind.is_empty() => {
            return Some(CatalogPrice {
                currency: currency.clone(),
                list_cents: None,
                list_label: None,
                member_cents: Some(*cents),
                member_label: label(*cents, currency),
                terms: terms.checked(None),
            });
        }
        (None, Some((cents, currency, _))) => (*cents, currency.clone()),
        (None, None) => return None,
    };

    // Amounts in two currencies can't be compared.
    let lower = lowest
        .filter(|(cents, code, _)| *cents != list_cents && code.eq_ignore_ascii_case(&currency));
    let priced = match lower {
        Some((cents, _, kind)) if lowest_is_public(&kind) && cents < list_cents => CatalogPrice {
            list_cents: Some(cents),
            list_label: label(cents, &currency),
            member_cents: None,
            member_label: None,
            terms: OfferTerms {
                regular_price_cents: Some(list_cents),
                regular_price_label: label(list_cents, &currency),
                ..terms
            }
            .checked(Some(cents)),
            currency,
        },
        member => {
            let member_cents = member.map(|(cents, _, _)| cents);
            CatalogPrice {
                list_cents: Some(list_cents),
                list_label: label(list_cents, &currency),
                member_cents,
                member_label: member_cents.and_then(|cents| label(cents, &currency)),
                terms: terms.checked(Some(list_cents)),
                currency,
            }
        }
    };
    Some(priced)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The amounts Audible Japan and Audible UK send, and the credit price
    /// every market sends.
    #[test]
    fn prices_follow_their_currency_and_carry_credits() {
        let yen = parse_catalog_price(&json!({
            "credit_price": 1.0,
            "list_price": { "base": 3500.0, "currency_code": "JPY", "type": "list" },
            "lowest_price": { "base": 3500.0, "currency_code": "JPY", "type": "list" }
        }))
        .unwrap();
        assert_eq!(yen.list_cents, Some(3500));
        assert_eq!(yen.list_label.as_deref(), Some("¥3500"));
        assert_eq!(yen.member_cents, None);
        assert_eq!(yen.terms.credit_price, Some(1));
        assert_eq!(yen.terms.regular_price_cents, None);

        for odd in [json!(0.5), json!(0.0), json!(-1), json!(1e9), json!("1")] {
            let priced = parse_catalog_price(&json!({
                "credit_price": odd,
                "list_price": { "base": 9.99, "currency_code": "GBP" }
            }))
            .unwrap();
            assert_eq!(priced.terms.credit_price, None, "{odd}");
            assert_eq!(priced.list_label.as_deref(), Some("£9.99"));
        }
    }

    /// A lower price open to everyone is a sale on the list price; one for
    /// members, or of an unknown kind, is a member price.
    #[test]
    fn a_public_lowest_price_is_a_sale() {
        let priced = |kind: &str| {
            parse_catalog_price(&json!({
                "list_price": { "base": 29.99, "currency_code": "USD", "type": "list" },
                "lowest_price": { "base": 4.99, "currency_code": "USD", "type": kind }
            }))
            .unwrap()
        };
        let sale = priced("sale");
        assert_eq!(sale.list_cents, Some(499));
        assert_eq!(sale.member_cents, None);
        assert_eq!(sale.terms.regular_price_cents, Some(2999));
        assert_eq!(sale.terms.regular_price_label.as_deref(), Some("$29.99"));
        for kind in ["member", "", "plus"] {
            let member = priced(kind);
            assert_eq!(member.list_cents, Some(2999), "{kind}");
            assert_eq!(member.member_cents, Some(499), "{kind}");
            assert_eq!(member.terms.regular_price_cents, None, "{kind}");
        }
        // Without a list price there is nothing to call it reduced from.
        let alone = parse_catalog_price(&json!({
            "lowest_price": { "base": 4.99, "currency_code": "USD", "type": "sale" }
        }))
        .unwrap();
        assert_eq!(alone.list_cents, Some(499));
        assert_eq!(alone.member_cents, None);
        assert_eq!(alone.terms.regular_price_cents, None);
    }

    #[test]
    fn audible_price_json_member_and_list() {
        let price = json!({
            "credit_price": 1.0,
            "list_price": {
                "base": 25.219999313354492,
                "currency_code": "USD",
                "type": "list"
            },
            "lowest_price": {
                "base": 14.95,
                "currency_code": "USD",
                "type": "member"
            }
        });
        let priced = parse_catalog_price(&price).unwrap();
        assert_eq!(priced.member_cents, Some(1495));
        assert_eq!(priced.member_label.as_deref(), Some("$14.95"));
        assert_eq!(priced.list_cents, Some(2522));
        assert_eq!(priced.list_label.as_deref(), Some("$25.22"));
    }
}
