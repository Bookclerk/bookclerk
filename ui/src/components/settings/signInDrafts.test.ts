import { describe, expect, it } from "vitest";
import type { OidcBrokerConfigView, OidcProviderConfigView } from "@/lib/api";
import {
  appDraft,
  appWrite,
  newProviderDraft,
  parseRoleMap,
  plainOrigin,
  providerDraft,
  providerStatus,
  providerUpdate,
  signInUpdate,
} from "./signInDrafts";

/** A stored provider with the given parts. */
function provider(parts: Partial<OidcProviderConfigView> = {}): OidcProviderConfigView {
  return {
    id: "google",
    name: "Google",
    preset: "google",
    issuer: null,
    client_id: "abc",
    scopes: ["openid"],
    provision: "allowlist",
    default_role: "member",
    role_claim: "groups",
    role_map: {},
    link_by_email: true,
    allowed_email_domains: ["example.com"],
    allowed_emails: [],
    allowed_subjects: [],
    has_client_secret: true,
    has_apple_private_key: false,
    secret_source: "store",
    ...parts,
  } as OidcProviderConfigView;
}

/** The stored settings with the given providers. */
function stored(providers: OidcProviderConfigView[]): OidcBrokerConfigView {
  return {
    enabled: true,
    allowed_email_domains: ["example.org"],
    public_origin: "https://books.example.org",
    providers,
  } as unknown as OidcBrokerConfigView;
}

describe("signInUpdate", () => {
  const two = stored([provider(), provider({ id: "github", preset: "github" })]);

  it("sends the stored rest with one row's change", () => {
    const update = signInUpdate(two, { enabled: false });
    expect(update.enabled).toBe(false);
    expect(update.allowed_email_domains).toEqual(["example.org"]);
    expect(update.public_origin).toBe("https://books.example.org");
    expect(update.providers.map((p) => p.id)).toEqual(["google", "github"]);
  });

  it("never sends a secret it did not change", () => {
    for (const sent of signInUpdate(two, { domains: [] }).providers) {
      expect(sent).not.toHaveProperty("client_secret");
      expect(sent).not.toHaveProperty("apple_private_key");
    }
  });

  it("replaces, adds and removes one provider", () => {
    const renamed = { ...providerUpdate(providerDraft(provider())), name: "Work" };
    expect(
      signInUpdate(two, { provider: { index: 0, update: renamed } }).providers.map((p) => p.name),
    ).toEqual(["Work", "Google"]);
    expect(
      signInUpdate(two, { provider: { index: null, update: renamed } }).providers,
    ).toHaveLength(3);
    expect(signInUpdate(two, { removeProvider: 0 }).providers.map((p) => p.id)).toEqual(["github"]);
  });
});

describe("a provider's row", () => {
  it("saves back what it read", () => {
    const view = provider({ role_map: { "cn=staff,dc=x": "administrator" } });
    const update = providerUpdate(providerDraft(view));
    expect(signInUpdate(stored([view]), {}).providers).toEqual([update]);
  });

  it("sends a typed secret, and an empty one to remove it", () => {
    const draft = providerDraft(provider());
    expect(providerUpdate({ ...draft, clientSecret: " s3 " }).client_secret).toBe("s3");
    expect(providerUpdate({ ...draft, clearSecret: true }).client_secret).toBe("");
  });

  it("starts a new one closed to strangers, with a free id", () => {
    const draft = newProviderDraft("google", ["google", "google-2"]);
    expect(draft.id).toBe("google-3");
    expect(draft.provision).toBe("allowlist");
    expect(newProviderDraft(null, []).linkByEmail).toBe(false);
  });

  it("says what is missing before who may sign in", () => {
    expect(providerStatus(provider({ client_id: "" }))).toBe("Client ID missing");
    expect(providerStatus(provider({ has_client_secret: false }))).toBe("Client secret missing");
    expect(providerStatus(provider({ preset: "apple", has_client_secret: false }))).toBe(
      "Apple key missing",
    );
    expect(providerStatus(provider({ provision: "invite_only" }))).toBe("Patrons already here");
  });
});

describe("parseRoleMap", () => {
  it("splits at the last sign, so a directory name stays whole", () => {
    expect(parseRoleMap("cn=admins,dc=x = administrator\nstaff: member\nnothing\n= owner")).toEqual(
      {
        "cn=admins,dc=x": "administrator",
        staff: "member",
      },
    );
  });
});

describe("plainOrigin", () => {
  it("drops slashes and names loopback localhost", () => {
    expect(plainOrigin(" https://books.example.org// ")).toBe("https://books.example.org");
    expect(plainOrigin("http://127.0.0.1:8787/")).toBe("http://localhost:8787");
    expect(plainOrigin("http://[::1]:8787")).toBe("http://localhost:8787");
    expect(plainOrigin("books")).toBe("books");
  });
});

describe("an app's row", () => {
  it("starts a new app on, without a secret", () => {
    expect(appWrite({ ...appDraft(null), clientId: " player " })).toEqual({
      client_id: "player",
      name: null,
      redirect_uris: [],
      confidential: false,
      issue_refresh_token: true,
      allowed_scopes: ["openid", "profile", "email"],
      enabled: true,
    });
  });
});
