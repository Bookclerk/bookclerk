"""What an offer says beyond its price crosses the wire, and may be left out."""

from __future__ import annotations

import unittest
from typing import Any

from bookclerk_plugin_sdk import _wire as wire

TERMS: dict[str, Any] = {
    "regularPriceCents": 1999,
    "regularPriceLabel": "$19.99",
    "saleEndsAt": "2027-01-03T23:59:59Z",
    "creditPrice": 1,
    "creditSale": "refused",
}
"""Every field a sale and a credit price add."""


def _hint(value: dict[str, Any]) -> dict[str, Any]:
    codec = wire._purchase_hint_codec
    return wire._decode_message(codec, wire._encode_message(codec, value))


class OfferTermsTest(unittest.TestCase):
    def test_terms_round_trip(self) -> None:
        sent = {"productId": "p", "priceCents": 499, **TERMS}
        read = _hint(sent)
        for key, value in sent.items():
            self.assertEqual(read[key], value, key)

    def test_a_hint_without_terms_encodes_and_reads_as_before(self) -> None:
        read = _hint({"productId": "p", "priceCents": 499})
        for key in TERMS:
            self.assertIsNone(read.get(key), key)

    def test_an_unknown_credit_sale_is_the_same_as_none(self) -> None:
        read = _hint({"productId": "p", "creditSale": "unknown"})
        self.assertIsNone(read.get("creditSale"))


if __name__ == "__main__":
    unittest.main()
