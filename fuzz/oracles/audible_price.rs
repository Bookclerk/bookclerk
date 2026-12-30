//! Shared oracle for the `audible_price` fuzz target and the Audible
//! plugin's corpus replay test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is the `price` object of one Audible catalog product, as JSON.
//! What the object states is read here a second time, and the amounts are
//! converted with a table of decimals of the oracle's own. The invariants:
//!
//! - there is a price exactly when `list_price` or `lowest_price` states a
//!   plausible amount;
//! - every price is within half a minor unit of the amount it was read from
//!   (zero for a negative one), and has a label, `FREE` exactly at zero;
//! - a regular price comes only with a `lowest_price` of type `sale` or
//!   `list` in the list price's own currency; it is the list price, and
//!   above the price;
//! - a member price is the `lowest_price`, and never of those two types when
//!   it is below the list price;
//! - credits are the whole number `credit_price` states, from 1 to 100;
//! - reading the same object twice gives the same hint.

use bookclerk_plugin_source_audible::catalog::price_hint;
use serde_json::Value;

/// The amount and currency code a price node states.
fn stated(price: &Value, key: &str) -> Option<(f64, String)> {
    let node = price.get(key)?;
    let amount = node.get("base")?.as_f64()?;
    let code = node
        .get("currency_code")
        .and_then(Value::as_str)
        .unwrap_or("USD");
    Some((amount, code.trim().to_ascii_uppercase()))
}

/// How many minor units a major unit of `code` has.
fn units(code: &str) -> f64 {
    match code {
        "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX"
        | "VND" | "VUV" | "XAF" | "XOF" | "XPF" => 1.0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 1000.0,
        _ => 100.0,
    }
}

/// Whether an amount is one a store could mean: finite, and at most 1e12
/// minor units once rounded.
fn plausible(node: &(f64, String)) -> bool {
    let minor = (node.0 * units(&node.1)).round();
    minor.is_finite() && minor <= 1e12
}

/// Whether `cents` is the amount `node` states.
#[allow(clippy::cast_precision_loss)]
fn is_amount(cents: i64, node: &(f64, String)) -> bool {
    let exact = (node.0 * units(&node.1)).max(0.0);
    (cents as f64 - exact).abs() <= 0.5 + exact * 1e-12
}

/// Checks every invariant on one input.
///
/// # Arguments
///
/// * `data` - The input; anything but JSON is skipped.
///
/// # Returns
///
/// Whether the input states a price.
pub fn check(data: &[u8]) -> bool {
    let Ok(price) = serde_json::from_slice::<Value>(data) else {
        return false;
    };
    let hint = price_hint(&price);
    assert_eq!(
        format!("{hint:?}"),
        format!("{:?}", price_hint(&price)),
        "a second read differs"
    );
    let list = stated(&price, "list_price").filter(plausible);
    let lowest = stated(&price, "lowest_price").filter(plausible);
    let Some(hint) = hint else {
        assert!(list.is_none() && lowest.is_none(), "a stated price is lost");
        return false;
    };
    let kind = price
        .pointer("/lowest_price/type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let public = kind == "sale" || kind == "list";
    let terms = &hint.terms;

    for (cents, label) in [
        (hint.price_cents, &hint.price_label),
        (hint.list_price_cents, &hint.list_price_label),
        (hint.member_price_cents, &hint.member_price_label),
        (terms.regular_price_cents, &terms.regular_price_label),
    ] {
        assert_eq!(cents.is_some(), label.is_some(), "a price and its label");
        if let (Some(cents), Some(label)) = (cents, label) {
            assert!(cents >= 0, "{cents}");
            assert_eq!(cents == 0, label == "FREE", "{cents} reads {label}");
        }
    }
    assert_eq!(
        hint.price_cents,
        hint.member_price_cents.or(hint.list_price_cents),
        "the price is what the caller could pay least"
    );
    assert!(hint.price_cents.is_some(), "a hint without a price");

    if let Some(regular) = terms.regular_price_cents {
        let (list, lowest) = (list.as_ref().unwrap(), lowest.as_ref().unwrap());
        assert!(public, "a sale of type {kind:?}");
        assert_eq!(list.1, lowest.1, "a sale across currencies");
        assert!(
            is_amount(regular, list),
            "the regular price is the list price"
        );
        let price = hint.list_price_cents.unwrap();
        assert!(is_amount(price, lowest) && regular > price, "{price}");
        assert_eq!(hint.member_price_cents, None);
    } else if let Some(cents) = hint.list_price_cents {
        let node = list.as_ref().or(lowest.as_ref()).unwrap();
        assert!(is_amount(cents, node), "{cents} is not {node:?}");
    }
    if let Some(member) = hint.member_price_cents {
        assert!(is_amount(member, lowest.as_ref().unwrap()), "{member}");
        let below = hint.list_price_cents.is_some_and(|list| member < list);
        assert!(!(public && below), "a public price kept from non-members");
    }
    if let Some(credits) = terms.credit_price {
        assert!((1..=100).contains(&credits), "{credits} credits");
        let raw = price["credit_price"].as_f64().unwrap();
        assert_eq!(raw.round().to_string(), credits.to_string());
    }
    true
}
