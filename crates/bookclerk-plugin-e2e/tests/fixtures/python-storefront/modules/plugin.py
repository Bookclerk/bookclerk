"""A storefront in Python that signs in, scans and fetches from memory.

``tests/workerd_python_storefront.rs`` runs it in a jailed isolate and calls
it through the host's own storefront adapter. It has no network grant: what
it proves is that the Python SDK's storefront crosses the packaged runtime.
"""

import json
from typing import Any

from bookclerk_plugin_sdk.workerd import (
    BookclerkEntrypoint,
    PluginError,
    StorefrontEntrypoint,
)

PASSWORD = "@PASSWORD@"
"""The one password the store accepts: the test writes a fresh one here."""

TITLES = [("P-1", "First"), ("P-2", "Second"), ("P-3", "Third")]
"""The account's library: product id and title, listed two per page."""

PAGE = 2
"""Titles in one scan page."""


def token_of(credentials: Any) -> str:
    """The token in a credential blob ``login`` made.

    Args:
        credentials: The blob the host kept, as bytes.

    Returns:
        The token.

    Raises:
        PluginError: ``unauthorized`` when the host sent no blob, or not ours.
    """
    if not isinstance(credentials, bytes) or not credentials:
        raise PluginError("unauthorized", "sign in first")
    token = json.loads(credentials).get("token")
    if token != "python-token":
        raise PluginError("unauthorized", "the token is not ours")
    return token


class Storefront(StorefrontEntrypoint):
    """``storefront`` entrypoint over :data:`TITLES`."""

    async def login(self, params: dict[str, Any]) -> dict[str, Any]:
        """Sign in with a password (``LoginParams`` → ``LoginResult``)."""
        email = params.get("email", "")
        if params.get("password") != PASSWORD:
            raise PluginError("unauthorized", "wrong password")
        return {
            "account": {
                "accountId": email,
                "source": "python_store",
                "marketplace": params["marketplace"],
                "label": email,
                "scanEnabled": True,
            },
            "credentials": json.dumps({"token": "python-token"}).encode(),
        }

    async def scan(self, params: dict[str, Any]) -> dict[str, Any]:
        """List one page of :data:`TITLES` (``ScanParams`` → ``ScanPage``)."""
        token_of(params["credential"]["credentials"])
        start = int(params["cursor"] or "0")
        end = start + PAGE
        shelf = self.env.CONFIG["shelf"]
        last = end >= len(TITLES)
        return {
            "books": [
                {
                    "accountId": params["accountId"],
                    "productId": product_id,
                    "title": f"{title} ({shelf})",
                    "workKind": "book",
                    "expressionKind": "narration",
                    "mediaKind": "audio",
                    "identifiers": [],
                    "credits": [],
                    "seriesEntries": [],
                    "abridgement": "unknown",
                    "genres": [],
                    "explicitness": "unknown",
                    "entitlement": "purchase",
                    "access": "available",
                }
                for product_id, title in TITLES[start:end]
            ],
            "removed": [],
            "nextCursor": "" if last else str(end),
            "syncToken": "",
            "complete": last,
            "storePages": 1,
        }

    async def fetchTitle(self, params: dict[str, Any]) -> dict[str, Any]:
        """Hand back three parts (``FetchTitleParams`` → ``PlainFetch``).

        The first body is bytes; the others are made when the host reads
        them, as bytes and as the ``Response`` a ``fetch`` would answer.
        """
        token_of(params.get("credentials"))
        title_id = params["titleId"]
        if title_id not in dict(TITLES):
            raise PluginError("not_found", f"no title {title_id}")

        async def second() -> bytes:
            return b"ID3 second part of " + title_id.encode()

        async def third() -> Any:
            from js import Response

            return Response.new(f"ID3 third part of {title_id}")

        return {
            "mediaKind": "audio",
            "files": [
                {
                    "key": f"part-000{number}",
                    "role": "part",
                    "contentType": "audio/mpeg",
                    "startOffset": 0,
                    "body": body,
                }
                for number, body in enumerate(
                    (b"ID3 first part of " + title_id.encode(), second, third), start=1
                )
            ],
            "chapters": [],
            "chapterKind": "unknown",
        }


class Default(BookclerkEntrypoint):
    """Identity the host merges over ``plugin.toml``."""

    async def describe(self) -> dict[str, Any]:
        """Password sign-in, and no catalog."""
        return {"displayName": "Python storefront fixture", "portalAuthMode": "password"}
