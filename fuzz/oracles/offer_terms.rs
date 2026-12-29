//! Shared oracle for the `offer_terms` fuzz target and the
//! `bookclerk-storefront` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is the offer a storefront guest puts on a catalog hit and on a
//! purchase hint, one field per line and an empty line for an absent one:
//! price, price label, list price, list price label, member price, member
//! price label, regular price, regular price label, sale end, credit price
//! and credit sale (`accepted` or `refused`). The host's conversion of both
//! is checked against the rules restated here:
//!
//! - every price is the one stated, or zero when only a `free` label is;
//! - a regular price, its label and a sale end are kept exactly when the
//!   regular price is above what someone without an account pays, and then
//!   as stated;
//! - a kept sale end reads as the date and time stated, at the offset
//!   stated, and a plain `YYYY-MM-DDTHH:MM:SSZ` time is never lost;
//! - a credit price is kept exactly when it is 1 to 1,000 and not refused,
//!   and then credits are accepted; a refusal is always kept;
//! - the converted offer goes back over the wire and converts to itself.

use bookclerk_plugin_abi as abi;
use bookclerk_storefront::{CatalogHit, CreditSale, OfferTerms, SourcePurchaseHint};
use chrono::{DateTime, Utc};

/// The offer one input states, field by field.
struct Stated {
    /// What the caller pays, in minor units.
    price: Option<i64>,
    /// The store's text for `price`.
    price_label: Option<String>,
    /// What someone without an account pays, on a purchase hint.
    list: Option<i64>,
    /// The store's text for `list`.
    list_label: Option<String>,
    /// What a member pays.
    member: Option<i64>,
    /// The store's text for `member`.
    member_label: Option<String>,
    /// What the price is said to be reduced from.
    regular: Option<i64>,
    /// The store's text for `regular`.
    regular_label: Option<String>,
    /// When the sale is said to end.
    ends: Option<String>,
    /// Credits asked for.
    credits: Option<i64>,
    /// Whether credits are taken.
    sale: Option<abi::CreditSale>,
}

/// Reads the input's lines; a missing or empty line is an absent field, and
/// so is a number that is none.
fn stated(data: &[u8]) -> Stated {
    let text = String::from_utf8_lossy(data);
    let mut lines = text.split('\n');
    let mut next = || {
        lines
            .next()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
    };
    let number = |line: Option<String>| line.and_then(|line| line.parse().ok());
    Stated {
        price: number(next()),
        price_label: next(),
        list: number(next()),
        list_label: next(),
        member: number(next()),
        member_label: next(),
        regular: number(next()),
        regular_label: next(),
        ends: next(),
        credits: number(next()),
        sale: match next().as_deref() {
            Some("accepted") => Some(abi::CreditSale::Accepted),
            Some("refused") => Some(abi::CreditSale::Refused),
            _ => None,
        },
    }
}

/// The price a number and its label state together.
fn price(cents: Option<i64>, label: Option<&String>) -> Option<i64> {
    let free = label.is_some_and(|label| label.trim().eq_ignore_ascii_case("free"));
    match cents {
        Some(cents) => Some(cents),
        None if free => Some(0),
        None => None,
    }
}

/// Whether `text` is a plain UTC time to the second, on a day every month
/// has.
fn is_plain_time(text: &str) -> bool {
    let shape = b"0000-00-00T00:00:00Z";
    let bytes = text.as_bytes();
    let fits = bytes.len() == shape.len()
        && bytes.iter().zip(shape).all(|(byte, shape)| {
            if *shape == b'0' {
                byte.is_ascii_digit()
            } else {
                byte == shape
            }
        });
    let within = |from: usize, low: &str, high: &str| {
        text.get(from..from + 2)
            .is_some_and(|part| low <= part && part <= high)
    };
    fits && within(5, "01", "12")
        && within(8, "01", "28")
        && within(11, "00", "23")
        && within(14, "00", "59")
        && within(17, "00", "59")
}

/// Checks a kept or dropped sale end against the text it was read from.
fn check_end(kept: Option<DateTime<Utc>>, text: Option<&String>) {
    let Some(at) = kept else {
        assert!(
            !text.is_some_and(|text| is_plain_time(text)),
            "a stated sale end is lost: {text:?}"
        );
        return;
    };
    let Some(text) = text else {
        panic!("a sale end nobody stated: {at}");
    };
    let Ok(read) = DateTime::parse_from_rfc3339(text) else {
        panic!("a sale end that is no time: {text:?}");
    };
    let shown = at.with_timezone(&read.timezone()).to_rfc3339();
    assert_eq!(shown.get(..10), text.get(..10), "another day");
    assert_eq!(shown.get(11..19), text.get(11..19), "another time of day");
}

/// Checks converted terms against what the input states.
///
/// # Arguments
///
/// * `terms` - The terms the host kept.
/// * `stated` - The offer as the guest sent it.
/// * `public` - What someone without an account pays.
fn check_terms(terms: &OfferTerms, stated: &Stated, public: Option<i64>) {
    let sale = match (stated.regular, public) {
        (Some(regular), Some(public)) => regular > public,
        _ => false,
    };
    if sale {
        assert_eq!(terms.regular_price_cents, stated.regular);
        assert_eq!(terms.regular_price_label, stated.regular_label);
        check_end(terms.sale_ends_at, stated.ends.as_ref());
    } else {
        assert_eq!(terms.regular_price_cents, None, "a sale without a cut");
        assert_eq!(terms.regular_price_label, None);
        assert_eq!(terms.sale_ends_at, None, "the end of no sale");
    }
    let refused = stated.sale == Some(abi::CreditSale::Refused);
    let credits = match stated.credits {
        Some(credits) if credits > 0 && credits <= 1_000 && !refused => Some(credits),
        _ => None,
    };
    assert_eq!(terms.credit_price, credits);
    let taken = if refused {
        CreditSale::Refused
    } else if credits.is_some() || stated.sale == Some(abi::CreditSale::Accepted) {
        CreditSale::Accepted
    } else {
        CreditSale::Unknown
    };
    assert_eq!(terms.credit_sale, taken);
}

/// Checks every invariant on one input.
///
/// # Arguments
///
/// * `data` - The offer, one field per line.
///
/// # Returns
///
/// The terms the host kept on the catalog hit and on the purchase hint.
pub fn check(data: &[u8]) -> (OfferTerms, OfferTerms) {
    let stated = stated(data);
    let paid = price(stated.price, stated.price_label.as_ref());
    let list = price(stated.list, stated.list_label.as_ref());
    let member = price(stated.member, stated.member_label.as_ref());

    let hit = CatalogHit::from(abi::CatalogHit {
        price_cents: stated.price,
        price_label: stated.price_label.clone(),
        member_price_cents: stated.member,
        member_price_label: stated.member_label.clone(),
        regular_price_cents: stated.regular,
        regular_price_label: stated.regular_label.clone(),
        sale_ends_at: stated.ends.clone(),
        credit_price: stated.credits,
        credit_sale: stated.sale,
        ..abi::CatalogHit::default()
    });
    assert_eq!((hit.price_cents, hit.member_price_cents), (paid, member));
    check_terms(&hit.terms, &stated, paid);
    let again = CatalogHit::from(abi::CatalogHit::from(hit.clone()));
    assert_eq!(again.terms, hit.terms, "a hit's terms change on the wire");
    assert_eq!(
        (again.price_cents, again.member_price_cents),
        (paid, member)
    );

    let hint = SourcePurchaseHint::from(abi::PurchaseHint {
        price_cents: stated.price,
        price_label: stated.price_label.clone(),
        list_price_cents: stated.list,
        list_price_label: stated.list_label.clone(),
        member_price_cents: stated.member,
        member_price_label: stated.member_label.clone(),
        regular_price_cents: stated.regular,
        regular_price_label: stated.regular_label.clone(),
        sale_ends_at: stated.ends.clone(),
        credit_price: stated.credits,
        credit_sale: stated.sale,
        ..abi::PurchaseHint::default()
    });
    assert_eq!(
        (
            hint.price_cents,
            hint.list_price_cents,
            hint.member_price_cents
        ),
        (paid, list, member)
    );
    let public = if list.is_some() { list } else { paid };
    check_terms(&hint.terms, &stated, public);
    let again = SourcePurchaseHint::from(abi::PurchaseHint::from(hint.clone()));
    assert_eq!(again.terms, hint.terms, "a hint's terms change on the wire");
    assert_eq!(
        (
            again.price_cents,
            again.list_price_cents,
            again.member_price_cents
        ),
        (paid, list, member)
    );
    (hit.terms, hint.terms)
}
