import { describe, expect, it } from "vitest";
import type { PluginConsentResponse, PluginSettingOption, PluginSettingsGroup } from "@/lib/api";
import {
  documentValue,
  enabledOption,
  findPlugin,
  optionProblem,
  optionShown,
  pluginGroups,
  pluginKind,
  pluginLoaded,
  pluginName,
  pluginOn,
  pluginPermissions,
  pluginRef,
  pluginRuns,
  pluginState,
  pluginVersionLine,
} from "@/lib/plugins";

const running = {
  deployment_id: "d-1",
  node_id: "here",
  desired: "present",
  revision: 1,
  status: "healthy",
  applied_config_revision: 1,
  observed_at: "2026-01-15T12:00:00Z",
};

function plugin(over: Partial<PluginSettingsGroup> = {}): PluginSettingsGroup {
  return {
    id: "libro",
    family: "source",
    plugin_instance_id: "inst-1",
    is_default: true,
    deployment: running,
    settings: [],
    ...over,
  };
}

function option(over: Partial<PluginSettingOption> = {}): PluginSettingOption {
  return { key: "k", label: "K", value: "", value_type: "string", ...over };
}

const consent = {
  covered: true,
  existing: null,
  request: { networkMode: "domains", domains: ["libro.fm"], bindings: [] },
  limits: {},
} as unknown as PluginConsentResponse;

describe("what a plugin is for", () => {
  it("goes by what it provides, then by its family", () => {
    expect(pluginKind(plugin({ family: "integration", entrypoints: ["notifier"] }))).toBe(
      "players",
    );
    expect(pluginKind(plugin({ entrypoints: ["metadata", "storefront"] }))).toBe("stores");
    expect(pluginKind(plugin({ family: "output" }))).toBe("storage");
    expect(pluginKind(plugin({ family: "integration" }))).toBe("other");
  });

  it("groups under headings in order, without empty ones", () => {
    const groups = pluginGroups([plugin({ family: "database" }), plugin(), plugin({ id: "echo" })]);
    expect(groups.map((group) => [group.label, group.plugins.length])).toEqual([
      ["Bookstores", 2],
      ["Database and search", 1],
    ]);
  });
});

describe("naming a plugin", () => {
  it("prefers the operator's name, then the plugin's own", () => {
    expect(pluginName(plugin({ display_name: "Mine", name: "Libro.fm" }))).toBe("Mine");
    expect(pluginName(plugin({ display_name: " ", name: "Libro.fm" }))).toBe("Libro.fm");
    expect(pluginName(plugin())).toBe("libro");
  });

  it("gives each instance an address of its own that finds it again", () => {
    const second = plugin({ plugin_instance_id: "inst-2", is_default: false });
    const odd = plugin({ id: "file:///srv/x#y", plugin_instance_id: "inst-3" });
    const adapter = plugin({ id: "sqlite", plugin_instance_id: undefined });
    const all = [plugin(), second, odd, adapter];
    expect(all.map((one) => pluginRef(one, all))).toEqual(["libro", "inst-2", "inst-3", "sqlite"]);
    for (const one of all) expect(findPlugin(all, pluginRef(one, all))).toBe(one);
    expect(findPlugin(all, "inst-1")).toBe(all[0]);
    expect(findPlugin(all, "nothing")).toBeUndefined();
  });

  it("tells two plugins apart that call themselves the same", () => {
    const mine = plugin({ plugin_key: "path:/srv/libro#libro", plugin_instance_id: "inst-9" });
    const all = [plugin(), mine];
    expect(all.map((one) => pluginRef(one, all))).toEqual(["inst-1", "inst-9"]);
    for (const one of all) expect(findPlugin(all, pluginRef(one, all))).toBe(one);
  });

  it("says exactly which one it is", () => {
    expect(pluginVersionLine(plugin({ version: "0.2.0", provenance: "platform_bundled" }))).toBe(
      "libro, version 0.2.0, comes with Bookclerk",
    );
    expect(pluginVersionLine(plugin({ is_default: false }))).toBe("libro, a second copy");
  });
});

describe("how a plugin does", () => {
  const adapter = plugin({
    id: "sqlite",
    family: "database",
    plugin_instance_id: undefined,
    deployment: undefined,
    settings: [option({ key: "database.sqlite.enabled", value: "true" })],
  });

  it("is on where it is deployed, or in use as the database", () => {
    expect(pluginOn(plugin())).toBe(true);
    expect(pluginOn(plugin({ deployment: { ...running, desired: "placed" } }))).toBe(true);
    expect(pluginOn(plugin({ deployment: { ...running, desired: "absent" } }))).toBe(false);
    expect(pluginOn(adapter)).toBe(true);
    expect(enabledOption(plugin())).toBeNull();
    expect(pluginState(adapter, undefined, false)).toEqual({ label: "In use", trouble: false });
  });

  it("knows whether this server loaded it", () => {
    expect(pluginLoaded({ "runtime.sources.inst-1.loaded": "true" }, plugin())).toBe(true);
    expect(pluginLoaded(undefined, plugin())).toBe(false);
  });

  it("keeps a storage fault beside where a placed destination runs", () => {
    const placed = plugin({
      family: "destination",
      placement: { replicas: "2", placed: 2, detail: "" },
      storage_sync: { mode: "scan", listing_error: "denied" },
    } as unknown as Partial<PluginSettingsGroup>);
    expect(pluginState(placed, consent, true)).toMatchObject({
      label: "On 2 of 2 branches. Could not list files",
      trouble: true,
    });
  });

  it("puts what needs the reader first", () => {
    const waiting = { ...consent, covered: false };
    const broken = plugin({ deployment: { ...running, status: "error", detail: "No key" } });
    expect(pluginState(broken, waiting, false).label).toBe("Waiting for you");
    expect(pluginState(broken, consent, false)).toEqual({
      label: "Not working",
      detail: "No key",
      trouble: true,
    });
    const off = plugin({ deployment: undefined });
    expect(pluginState(off, waiting, false)).toEqual({ label: "Off", trouble: false });
    expect(pluginState(plugin(), consent, true)).toMatchObject({
      label: "Running",
      trouble: false,
    });
  });
});

describe("a plugin's settings", () => {
  it("never shows a secret", () => {
    expect(optionShown(option({ secret: true, secret_set: true, value: "hunter2" }))).toBe(
      "Stored",
    );
    expect(optionShown(option({ secret: true }))).toBe("Not set");
  });

  it("shows a choice by its name", () => {
    const region = option({ value: "eu", choices: [{ value: "eu", label: "Frankfurt" }] });
    expect(optionShown(region)).toBe("Frankfurt");
    expect(optionProblem(region, "mars")).not.toBeNull();
    expect(optionProblem(region, "eu")).toBeNull();
  });

  it("stores typed values, and nothing for the default", () => {
    expect(documentValue(option({ value_type: "number" }), "4")).toBe(4);
    expect(optionProblem(option({ value_type: "number" }), "four")).toBe("Enter a number.");
    expect(documentValue(option({ value_type: "boolean" }), "true")).toBe(true);
    expect(documentValue(option(), "  ")).toBeNull();
    expect(documentValue(option(), " x ")).toBe(" x ");
  });
});

describe("pluginPermissions", () => {
  it("lists what is allowed, or what is asked while nothing is", () => {
    expect(pluginPermissions(consent)[0]).toMatchObject({ detail: "1 website: libro.fm" });
    const narrowed = {
      ...consent,
      existing: { ...consent.request, networkMode: "deny" },
    } as PluginConsentResponse;
    expect(pluginPermissions(narrowed)[0]).toMatchObject({ detail: "None" });
  });

  it("leaves nothing out of what a plugin can reach", () => {
    const wide = {
      ...consent,
      existing: {
        ...consent.request,
        tcp: [{ host: "db.lan", ports: [5432] }],
        addressCidrs: ["10.0.0.0/8"],
        allowUndeclaredPublicRedirects: true,
        ownUserAgentHosts: ["api.libro.fm"],
      },
      setting_destinations: [
        {
          setting: "url",
          label: "URL",
          network: "fetch",
          state: "approved",
          destination: "http://abs.lan:80",
        },
        {
          setting: "b",
          label: "B",
          network: "fetch",
          state: "pending",
          destination: "http://no.lan:80",
        },
      ],
    } as PluginConsentResponse;
    const detail = pluginPermissions(wide)[0]?.detail ?? "";
    for (const part of ["libro.fm", "db.lan:5432", "10.0.0.0/8", "send it on to", "api.libro.fm"]) {
      expect(detail).toContain(part);
    }
    expect(detail).toContain("http://abs.lan:80");
    expect(detail).not.toContain("no.lan");
  });

  it("names an address allowed beside any public website", () => {
    const network = (domains: string[]) =>
      pluginPermissions({ ...consent, request: { ...consent.request, domains } })[0]?.detail;
    expect(network(["*"])).toBe("Any public website");
    expect(network(["*", "api.libro.fm:8443"])).toBe("Any public website. Also: api.libro.fm:8443");
  });

  it("says where files and storage were pointed", () => {
    const mapped = {
      ...consent,
      existing: {
        ...consent.request,
        bindings: ["host_file:~/.aws", "host_file:~/.netrc", "bucket:COVERS"],
        hostFileTargets: { "~/.aws": "/mnt/secrets/aws" },
        bucketTargets: { COVERS: { destination: "inst-9", prefix: "covers/" } },
      },
      bucket_destinations: [{ id: "inst-9", label: "Shelf" }],
    } as PluginConsentResponse;
    const detail = pluginPermissions(mapped).find(({ icon }) => icon === "bindings")?.detail;
    expect(detail).toContain("~/.aws, at /mnt/secrets/aws");
    expect(detail).toContain("~/.netrc. ");
    expect(detail).toContain("COVERS, at covers/ in Shelf");
  });

  it("lists the events only for a plugin that asks for some", () => {
    const scope = {
      scope: "library.downloads:read",
      sentence: "Learn when a book is downloaded",
      sensitive: false,
      required: false,
    };
    const asks = {
      ...consent,
      request: { ...consent.request, scopes: [scope.scope] },
      scopes: [scope],
    } as PluginConsentResponse;
    const events = (one: PluginConsentResponse) =>
      pluginPermissions(one).find(({ icon }) => icon === "events")?.detail;
    expect(events(asks)).toBe("Learns about downloads");
    expect(events({ ...asks, existing: { ...asks.request, scopes: [] } })).toBe(
      "Learns and sends nothing",
    );
    expect(events(consent)).toBeUndefined();
  });
});

describe("pluginRuns", () => {
  it("tells a plugin that runs from one that is only on", () => {
    const status = (value: string) => plugin({ deployment: { ...running, status: value } });
    expect(pluginRuns(plugin())).toBe(true);
    expect(pluginRuns(status("running"))).toBe(true);
    expect(pluginRuns(status("materialized"))).toBe(false);
    expect(pluginRuns(status("error"))).toBe(false);
    expect(pluginRuns(plugin({ deployment: undefined }))).toBe(false);
  });

  it("asks this branch's own copy of a placed plugin, or else where it was placed", () => {
    const placed = (count: number, deployment: PluginSettingsGroup["deployment"]) =>
      plugin({
        deployment,
        placement: {
          replicas: 2,
          constraints: [],
          revision: 1,
          placed: count,
          detail: "",
          scheduled_at: running.observed_at,
          updated_at: running.observed_at,
        },
      });
    expect(pluginRuns(placed(1, undefined))).toBe(true);
    expect(pluginRuns(placed(0, undefined))).toBe(false);
    expect(pluginRuns(placed(1, { ...running, desired: "unplaced", status: "retired" }))).toBe(
      true,
    );
    expect(pluginRuns(placed(1, { ...running, desired: "placed" }))).toBe(true);
    expect(pluginRuns(placed(1, { ...running, desired: "placed", status: "error" }))).toBe(false);
  });
});
