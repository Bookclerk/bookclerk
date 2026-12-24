import type {
  OidcAsClient,
  OidcBrokerConfigView,
  OidcProviderConfigUpdate,
  OidcProviderConfigView,
  OidcProvisionMode,
  OidcSecretSource,
} from "@/lib/api";

/** A kind of account with a built-in setup; anything else is a company's own. */
export type SocialPreset = "google" | "github" | "apple" | "discord";

/** What each built-in kind starts with. */
export const SOCIAL_PRESETS: Record<SocialPreset, { name: string; scopes: string[] }> = {
  google: { name: "Google", scopes: ["openid", "profile", "email"] },
  github: { name: "GitHub", scopes: ["read:user", "user:email"] },
  apple: { name: "Apple", scopes: ["openid", "profile", "email"] },
  discord: { name: "Discord", scopes: ["identify", "email"] },
};

/** The built-in kinds, in the order their buttons show. */
export const SOCIAL_KINDS: readonly SocialPreset[] = ["google", "github", "apple", "discord"];

/** Who may sign in with a provider, in menu order. */
export const PROVISIONS: readonly [OidcProvisionMode, string][] = [
  ["allowlist", "The emails or domains below"],
  ["any", "Anyone with an account there"],
  ["invite_only", "Patrons already here"],
  ["mapped_role", "People in the groups below"],
];

/**
 * Splits a typed list.
 *
 * @param raw - Values separated by commas or spaces.
 * @returns The values, none empty.
 */
export function splitList(raw: string): string[] {
  return raw.split(/[\s,]+/).filter(Boolean);
}

/**
 * The built-in kind a provider is.
 *
 * @param preset - The preset as stored, in any capitals.
 * @returns The kind, or `null` for a company's own provider.
 */
export function socialPreset(preset: string | null | undefined): SocialPreset | null {
  const wanted = (preset ?? "").trim().toLowerCase();
  return SOCIAL_KINDS.find((kind) => kind === wanted) ?? null;
}

/** One provider as its row edits it. Lists are held as typed text. */
export interface ProviderDraft {
  /** The built-in kind, or `null` for a company's own provider. */
  preset: SocialPreset | null;
  /** Its short id, part of the identities it makes. */
  id: string;
  /** Its name on the sign-in page. */
  name: string;
  /** The company provider's address; empty for the built-in kinds. */
  issuer: string;
  /** The client id the provider gave. */
  clientId: string;
  /** A new client secret; empty keeps the stored one. */
  clientSecret: string;
  /** Removes the stored client secret. */
  clearSecret: boolean;
  /** Who may sign in. */
  provision: OidcProvisionMode;
  /** The role a new patron gets. */
  defaultRole: string;
  /** Attaches a sign-in to the patron with the same verified email. */
  linkByEmail: boolean;
  /** Allowed email domains. */
  domains: string;
  /** Allowed emails. */
  emails: string;
  /** Allowed subject ids. */
  subjects: string;
  /** Scopes asked for. */
  scopes: string;
  /** The claim that names a person's groups. */
  roleClaim: string;
  /** One `group = role` per line. */
  roleMap: string;
  /** Apple's team id. */
  appleTeamId: string;
  /** Apple's key id. */
  appleKeyId: string;
  /** A new Apple private key; empty keeps the stored one. */
  appleKey: string;
  /** Removes the stored Apple private key. */
  clearAppleKey: boolean;
}

/**
 * A stored provider as its row edits it.
 *
 * @param view - The provider as the server shows it.
 * @returns The draft, with no secrets.
 */
export function providerDraft(view: OidcProviderConfigView): ProviderDraft {
  return {
    preset: socialPreset(view.preset),
    id: view.id,
    name: view.name,
    issuer: view.issuer ?? "",
    clientId: view.client_id,
    clientSecret: "",
    clearSecret: false,
    provision: view.provision,
    defaultRole: view.default_role || "member",
    linkByEmail: view.link_by_email,
    domains: (view.allowed_email_domains ?? []).join(", "),
    emails: (view.allowed_emails ?? []).join(", "),
    subjects: (view.allowed_subjects ?? []).join(", "),
    scopes: view.scopes.join(", "),
    roleClaim: view.role_claim || "groups",
    roleMap: Object.entries(view.role_map ?? {})
      .map(([claim, role]) => `${claim} = ${role}`)
      .join("\n"),
    appleTeamId: view.apple_team_id ?? "",
    appleKeyId: view.apple_key_id ?? "",
    appleKey: "",
    clearAppleKey: false,
  };
}

/**
 * A provider about to be added.
 *
 * @param preset - The built-in kind, or `null` for a company's own.
 * @param taken - Ids already in use; a second Google becomes `google-2`.
 * @returns The draft its row starts from: only listed people may sign in.
 */
export function newProviderDraft(
  preset: SocialPreset | null,
  taken: readonly string[],
): ProviderDraft {
  const base = preset ?? "company";
  let id: string = base;
  for (let n = 2; taken.includes(id); n += 1) id = `${base}-${n}`;
  const meta = preset ? SOCIAL_PRESETS[preset] : null;
  return {
    preset,
    id,
    name: meta?.name ?? "",
    issuer: "",
    clientId: "",
    clientSecret: "",
    clearSecret: false,
    provision: "allowlist",
    defaultRole: "member",
    // A company's own provider may not check emails, so it starts off there.
    linkByEmail: preset !== null,
    domains: "",
    emails: "",
    subjects: "",
    scopes: (meta?.scopes ?? ["openid", "profile", "email"]).join(", "),
    roleClaim: "groups",
    roleMap: "",
    appleTeamId: "",
    appleKeyId: "",
    appleKey: "",
    clearAppleKey: false,
  };
}

/**
 * Reads a role map.
 *
 * @param text - One `group = role` (or `group: role`) per line; other lines
 *   are ignored.
 * @returns The role for each group.
 */
export function parseRoleMap(text: string): Record<string, string> {
  const map: Record<string, string> = {};
  for (const line of text.split("\n")) {
    // The last one: a group may be a directory name such as `cn=admins,dc=x`.
    const at = line.includes("=") ? line.lastIndexOf("=") : line.lastIndexOf(":");
    if (at < 0) continue;
    const claim = line.slice(0, at).trim();
    const role = line.slice(at + 1).trim();
    if (claim && role) map[claim] = role;
  }
  return map;
}

/**
 * What saving a provider sends.
 *
 * @param draft - The row's draft.
 * @returns The update; a secret is in it only when it changes.
 */
export function providerUpdate(draft: ProviderDraft): OidcProviderConfigUpdate {
  const meta = draft.preset ? SOCIAL_PRESETS[draft.preset] : null;
  const id = draft.id.trim() || draft.preset || "";
  const update: OidcProviderConfigUpdate = {
    id,
    name: draft.name.trim() || meta?.name || id,
    preset: draft.preset,
    issuer: draft.issuer.trim() || null,
    client_id: draft.clientId.trim(),
    scopes: splitList(draft.scopes),
    provision: draft.provision,
    default_role: draft.defaultRole,
    role_claim: draft.roleClaim.trim() || "groups",
    role_map: parseRoleMap(draft.roleMap),
    link_by_email: draft.linkByEmail,
    allowed_email_domains: splitList(draft.domains),
    allowed_emails: splitList(draft.emails),
    allowed_subjects: splitList(draft.subjects),
    apple_team_id: draft.appleTeamId.trim() || null,
    apple_key_id: draft.appleKeyId.trim() || null,
  };
  if (draft.clearSecret) update.client_secret = "";
  else if (draft.clientSecret.trim()) update.client_secret = draft.clientSecret.trim();
  if (draft.clearAppleKey) update.apple_private_key = "";
  else if (draft.appleKey.trim()) update.apple_private_key = draft.appleKey.trim();
  return update;
}

/**
 * What saving a stored provider again would send: the same, secrets kept.
 *
 * @param view - The provider as the server shows it.
 * @returns The update.
 */
function unchanged(view: OidcProviderConfigView): OidcProviderConfigUpdate {
  return {
    id: view.id,
    name: view.name,
    preset: view.preset ?? null,
    issuer: view.issuer ?? null,
    client_id: view.client_id,
    scopes: view.scopes,
    provision: view.provision,
    default_role: view.default_role,
    role_claim: view.role_claim,
    role_map: view.role_map ?? {},
    link_by_email: view.link_by_email,
    allowed_email_domains: view.allowed_email_domains ?? [],
    allowed_emails: view.allowed_emails ?? [],
    allowed_subjects: view.allowed_subjects ?? [],
    apple_team_id: view.apple_team_id ?? null,
    apple_key_id: view.apple_key_id ?? null,
  };
}

/** The parts of the sign-in settings one row saves; the rest stay as stored. */
export interface SignInChange {
  /** Whether the sign-in page shows the buttons. */
  enabled?: boolean;
  /** Email domains allowed with every provider. */
  domains?: string[];
  /** The library's public address; empty clears it. */
  publicOrigin?: string;
  /** A provider to add, or to store in place of the one at `index`. */
  provider?: { index: number | null; update: OidcProviderConfigUpdate };
  /** The index of a provider to remove. */
  removeProvider?: number;
}

/**
 * The whole settings document with one change made to it. The server stores
 * the document whole, so each row sends the stored rest with its own part.
 *
 * @param stored - The settings as last read.
 * @param change - The row's part.
 * @returns The document to save.
 */
export function signInUpdate(
  stored: OidcBrokerConfigView,
  change: SignInChange,
): {
  enabled: boolean;
  allowed_email_domains: string[];
  public_origin: string;
  providers: OidcProviderConfigUpdate[];
} {
  const { provider, removeProvider } = change;
  const providers = stored.providers.map((view, index) =>
    provider?.index === index ? provider.update : unchanged(view),
  );
  if (provider && provider.index === null) providers.push(provider.update);
  return {
    enabled: change.enabled ?? stored.enabled,
    allowed_email_domains: change.domains ?? stored.allowed_email_domains,
    public_origin: change.publicOrigin ?? stored.public_origin?.trim() ?? "",
    providers: providers.filter((_, index) => index !== removeProvider),
  };
}

/**
 * What a provider's row says about it.
 *
 * @param view - The provider as stored.
 * @returns What it is missing, or who may sign in with it.
 */
export function providerStatus(view: OidcProviderConfigView): string {
  if (!view.client_id.trim()) return "Client ID missing";
  if (socialPreset(view.preset) === "apple") {
    if (!view.has_apple_private_key && !view.has_client_secret) return "Apple key missing";
  } else if (!view.has_client_secret) {
    return "Client secret missing";
  }
  return PROVISIONS.find(([value]) => value === view.provision)?.[1] ?? "On";
}

/**
 * What the field for a client secret says under it.
 *
 * @param source - Where the stored secret is.
 * @param stored - Whether there is one.
 * @returns The hint.
 */
export function secretHint(source: OidcSecretSource, stored: boolean): string {
  if (!stored) return "Sealed when you save, and never shown again.";
  switch (source) {
    case "env":
      return "Set by a BOOKCLERK_OIDC_*_CLIENT_SECRET variable, which wins over one typed here.";
    case "config":
      return "Stored in config.toml. Saving moves it to the sealed store. Type to replace it.";
    case "store":
    case "none":
      return "Stored. Type to replace it.";
  }
}

/**
 * An address without its trailing slashes, with a loopback IP written as
 * `localhost` as passkeys and the tray use it.
 *
 * @param origin - The address as typed or detected.
 * @returns The address, empty when none was given.
 */
export function plainOrigin(origin: string): string {
  const trimmed = origin.trim().replace(/\/+$/, "");
  if (!URL.canParse(trimmed)) return trimmed;
  const url = new URL(trimmed);
  if (url.hostname !== "127.0.0.1" && url.hostname !== "[::1]") return trimmed;
  url.hostname = "localhost";
  return url.origin;
}

/** One app that signs in with Bookclerk, as its row edits it. */
export interface AppDraft {
  /** Its name. */
  name: string;
  /** Its client id. */
  clientId: string;
  /** Its return addresses, one a line. */
  redirects: string;
  /** Whether it has a client secret. */
  confidential: boolean;
  /** Whether it gets refresh tokens. */
  refresh: boolean;
  /** Whether it is told a patron's name and picture. */
  profile: boolean;
  /** Whether it is told a patron's email. */
  email: boolean;
  /** Whether patrons may sign in to it. */
  enabled: boolean;
}

/**
 * An app's row: the stored app, or an empty one to add.
 *
 * @param app - The app as stored.
 * @returns The draft.
 */
export function appDraft(app: OidcAsClient | null): AppDraft {
  const scopes = app?.allowed_scopes.map((s) => s.toLowerCase());
  return {
    name: app?.name ?? "",
    clientId: app?.client_id ?? "",
    redirects: (app?.redirect_uris ?? []).join("\n"),
    confidential: app ? app.confidential || app.has_secret : false,
    refresh: app?.issue_refresh_token ?? true,
    profile: scopes?.includes("profile") ?? true,
    email: scopes?.includes("email") ?? true,
    enabled: app ? app.enabled !== false : true,
  };
}

/**
 * What saving an app sends.
 *
 * @param draft - The row's draft.
 * @returns The app.
 */
export function appWrite(draft: AppDraft) {
  return {
    client_id: draft.clientId.trim(),
    name: draft.name.trim() || null,
    redirect_uris: draft.redirects
      .split("\n")
      .map((s) => s.trim())
      .filter(Boolean),
    confidential: draft.confidential,
    issue_refresh_token: draft.refresh,
    allowed_scopes: [
      "openid",
      ...(draft.profile ? ["profile"] : []),
      ...(draft.email ? ["email"] : []),
    ],
    enabled: draft.enabled,
  };
}
