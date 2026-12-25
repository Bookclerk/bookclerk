import { describe, expect, it } from "vitest";
import {
  addressesForReach,
  formatListenAddresses,
  listenProblem,
  listenReach,
  parseListenAddresses,
  portProblem,
} from "./listenAddress";

describe("parseListenAddresses", () => {
  it("reads IPv4, IPv6 and an address with no port", () => {
    expect(parseListenAddresses("127.0.0.1:9000, [::1]:9001,10.0.0.2")).toEqual([
      { host: "127.0.0.1", port: "9000" },
      { host: "::1", port: "9001" },
      { host: "10.0.0.2", port: "8787" },
    ]);
  });

  it("is this computer when nothing is stored", () => {
    expect(listenReach(parseListenAddresses(""))).toBe("computer");
  });
});

describe("formatListenAddresses", () => {
  it("round-trips a stored list", () => {
    const stored = "0.0.0.0:8787,[::]:8787";
    expect(formatListenAddresses(parseListenAddresses(stored))).toBe(stored);
  });

  it("reads localhost as an address, fills in the port and drops empty rows", () => {
    expect(
      formatListenAddresses([
        { host: "localhost", port: "" },
        { host: " ", port: "1" },
        { host: "[fe80::1]", port: "80" },
      ]),
    ).toBe("127.0.0.1:8787,[fe80::1]:80");
  });
});

describe("listenReach", () => {
  it("knows its own two lists in either order", () => {
    expect(listenReach(addressesForReach("network", "80"))).toBe("network");
    expect(listenReach([...addressesForReach("computer", "80")].reverse())).toBe("computer");
  });

  it("is custom for one address, two ports or a mix", () => {
    expect(listenReach([{ host: "127.0.0.1", port: "80" }])).toBe("custom");
    expect(
      listenReach([
        { host: "127.0.0.1", port: "80" },
        { host: "::1", port: "81" },
      ]),
    ).toBe("custom");
    expect(
      listenReach([
        { host: "127.0.0.1", port: "80" },
        { host: "::", port: "80" },
      ]),
    ).toBe("custom");
  });
});

describe("problems", () => {
  it("accepts ports from 1 to 65535 only", () => {
    expect(portProblem("1")).toBeNull();
    expect(portProblem("65535")).toBeNull();
    for (const port of ["", "0", "65536", "80a", "-1"]) expect(portProblem(port)).not.toBeNull();
  });

  it("wants an address, and a port on each", () => {
    expect(listenProblem([{ host: "", port: "80" }])).toMatch(/at least one/);
    expect(listenProblem([{ host: "::1", port: "x" }])).toMatch(/1 to 65535/);
    expect(listenProblem([{ host: "::1", port: "80" }])).toBeNull();
  });
});
