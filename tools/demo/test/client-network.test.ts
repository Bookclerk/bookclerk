// Which network an address counts against (client-network.ts).
import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { clientNetwork } from "../src/client-network.ts";

describe("clientNetwork", () => {
  it("keeps an IPv4 address and shortens an IPv6 one to its /64", () => {
    for (const [address, network] of [
      ["203.0.113.7", "203.0.113.7"],
      ["::ffff:203.0.113.7", "203.0.113.7"],
      ["2001:db8:1:2:3:4:5:6", "2001:db8:1:2::/64"],
      ["2001:0DB8:0001:0002:ffff::1", "2001:db8:1:2::/64"],
      ["2001:db8:1:3::1", "2001:db8:1:3::/64"],
      ["2001:db8::1", "2001:db8:0:0::/64"],
      ["::1", "0:0:0:0::/64"],
      ["1::", "1:0:0:0::/64"],
      [null, "unknown"],
      ["", "unknown"],
      [":::", "unknown"],
      ["2001:db8::1]/x", "unknown"],
    ] as const)
      assert.equal(clientNetwork(address), network, String(address));
  });
});
