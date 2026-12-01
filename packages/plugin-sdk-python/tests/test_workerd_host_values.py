"""``env.HOST_ENV`` / ``env.HOST_FILES``: approved host values at ``open``."""

from __future__ import annotations

import unittest


class HostValuesBindingTest(unittest.TestCase):
    """The bridge context's host values reach the author as read-only dicts."""

    def test_host_values_reach_env(self) -> None:
        """``hostEnv`` / ``hostFiles`` become ``HOST_ENV`` / ``HOST_FILES``."""
        from bookclerk_plugin_sdk.workerd import _invocation_env

        env = _invocation_env(
            {},
            {
                "hostEnv": {"AWS_PROFILE": "prod", "BAD": 7},
                "hostFiles": {"~/.aws/credentials": "[prod]\n"},
            },
        )
        self.assertEqual(env.HOST_ENV, {"AWS_PROFILE": "prod"})
        self.assertEqual(env.HOST_FILES, {"~/.aws/credentials": "[prod]\n"})

    def test_no_host_values_means_no_binding(self) -> None:
        """A context without host values leaves both bindings out."""
        from bookclerk_plugin_sdk.workerd import _invocation_env

        env = _invocation_env({}, {})
        self.assertIsNone(env.get("HOST_ENV"))
        self.assertIsNone(env.get("HOST_FILES"))

    def test_host_values_do_not_carry_over(self) -> None:
        """A later context without host values drops the earlier ones."""
        from bookclerk_plugin_sdk.workerd import _invocation_env

        first = _invocation_env({}, {"hostEnv": {"AWS_PROFILE": "prod"}})
        later = _invocation_env(first, {})
        self.assertIsNone(later.get("HOST_ENV"))


if __name__ == "__main__":
    unittest.main()
