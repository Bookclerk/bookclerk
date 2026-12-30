# bookclerk-plugin-source-audible

First-party Audible storefront plugin: a native guest binary the host runs
jailed, over [audible-rs](https://github.com/mkb79/audible-rs) for login,
library scan, catalog lookups and download + decrypt. The guest links
`bookclerk-storefront` and the plugin SDK, not the host's library, config or
media crates.

**Jail / network:** audible-rs opens HTTP sockets directly under coarse jail
outbound (`NetPolicy::Outbound`). It binds no listener: browser sign-in is
served by the host and handed to the guest's `loginRequest`. Native plugins
must **not** declare `capabilities.network.domains` (workerd-only hostname
allowlists). Prefer a workerd guest when you need enforceable domain filtering.

## audible-rs pin

```toml
git = "https://github.com/mkb79/audible-rs"
rev = "5a28f507072022ae7fd7f95a62e3bdc5e515d678"
```

The host keeps the Audible credentials (an audible-rs auth file, plus an
optional Widevine `.wvd`) sealed in the `encrypted_secrets` DB table with the
process DEK from `master.key` (XChaCha20-Poly1305), and passes them to the guest
on each call. The guest never opens the library database or `master.key`.
audible-rs is a library-only dependency here (`default-features = false`) and
does not link SQLite.

## Login

Accounts connect starts `loginStart`: the guest prepares audible-rs's
LoginServer under the sign-in path the host offers, the host serves those
pages on the library's own address and hands each browser request to the
guest (`loginRequest`), and the guest registers the device as Android
(needed for Widevine). It works the same on a server reached by its domain
name, on a branch and in the hosted demo. The guest runs the server in
its embedded mode: the first page asks only for the marketplace
(preselected from the browser's `Accept-Language`), and the finish page
points back to the library. That first page is a form the library writes
from `SignInResponse.form`, so password managers can fill it: the
marketplace, the Amazon email and the password. The guest submits them to
Amazon's sign-in form, shows Amazon's own error on a refusal, and hands the
browser Amazon's page when it asks for a one-time code, a puzzle or an
approval, or when the person chooses Amazon's page instead. It neither logs
nor keeps the password. The account's label is the holder's name from
Amazon's registration answer. There is **no** username/password flag: credentials are entered
in the browser. Amazon accounts with **2FA/MFA enabled require completing OTP**
(or SMS / mobile verification) during that browser step, so headless agents
need an interactive Desktop session or a TOTP seed.

## Authors

A library scan and a catalog answer both name an author by Audible's author
ASIN (`storeContributorId`), so the host knows one author on many books.
Audible gives narrators no id. Some authors are listed under two ASINs, one
of them with an empty record; `listContributor` then answers the biography
and photo of the other, when both are credited in one series under the same
name.

## Catalog detail and samples

The plugin declares `detailByProductId`: `catalogDetail` answers an ASIN
from Audible's public catalog, trying the US marketplace and then the
others for 8 seconds at most, without an account. It asks for the
`sample` response group (the only one that carries `sample_url`; `media`
does not), and its records carry the product's public `sample_url` as
`sampleUrl` when it is an `https` URL, so
a title's details can play
[Audible's sample](../../../../docs/adr/book-samples.md).

## Personal state

The plugin declares `personalReads` and `personalWrites` for the
position, finished mark, ratings, review and want-to-read shelf ([store state ADR](../../../../docs/adr/store-personal-state.md)).
The endpoints come from the Audible Android app; the request bodies and
reply parsers live in `bookclerk-audible-catalog::personal`, which the
`audible_personal` fuzz target covers.

| Field | Read | Write |
| --- | --- | --- |
| Position | `GET annotations/lastpositions?asins=…` (at most 25 ASINs a request, Audible's limit), with the runtime from `GET catalog/products` | `PUT lastpositions/{asin}` with the recording's ACR (below) |
| Finished | `GET stats/status/finished` (listed once per account and reused across batches for 2 minutes, or until a finished write) | `PUT stats/events` (`ManualMarkAsFinished` / `ManualMarkAsUnfinished`) |
| Ratings, review | `GET library/reviews/{asin}`, four at a time | `PUT catalog/review` |
| Wishlist | `GET collections/__WISHLIST/items`, page by page, with names from `GET catalog/products` | `POST` / `DELETE` on `collections/__WISHLIST/items` with the list's state token |

- A position names the recording by its content reference (ACR), which
  `GET content/{asin}/metadata?response_groups=content_reference` answers
  without a license request; the guest keeps each title's ACR for the
  process's lifetime. Audible refuses an ACR that does not belong to the
  title with a 400, so a kept ACR it refuses is looked up again once (the
  title got a new file version). Going back to the start saves a position
  of 0, which Audible keeps; Audible has no way to clear a position.
- Audible's positions count from the start of the full recording. With
  the `strip_brand_audio` setting on, the fetch reports the brand intro
  and outro it cut (`leadInCutMs`, `tailCutMs`), and the host shifts
  positions by the intro when it syncs, so a trimmed copy and Audible
  stay on the same spot. The outro counts as cut only when the audio
  reaches the place Audible's runtime says it starts: a runtime longer
  than the audio can leave the outro in, and then none is reported.
- Audible cannot clear a rating or remove a review through this API: an
  unrated overall rating or an empty review is refused as `unsupported`
  while the rest of the change is still sent. An unrated performance or
  story rating is left out; the guest first reads Audible's review, and
  when Audible holds that rating the change is refused as `unsupported`
  too (it may be a clear Audible cannot save, so it is not reported as
  applied).
- A server error fails the change for a retry. A 429, a 401 or an expired
  token another install keeps stops the batch: the reply carries the
  outcomes so far with the reason (and Audible's `Retry-After`), or the
  whole call fails with it when nothing was saved or refused yet. One
  write call spends at most 45 seconds on Audible (under the
  host's 60) and sends a few titles' reviews at once.
- The finished-mark listing is reused for two minutes per marketplace and
  account, forgotten before any finished write, and not kept when it ends
  on a page token that repeats or cannot be sent.
- A read of positions answers every title asked, so the host can send
  Bookclerk's position to one Audible has none for. A position that does
  not read goes out as a change time alone, which the host leaves be.
- The wishlist is the only shelf Audible keeps, so a title's reading status
  is *want to read* or *none*. `listWantedTitles` lists it, and titles are
  found by ASIN. A title the catalog no longer describes is left out of the
  list, and its shelf still says it is wanted, so its wish stays.
- A read answers by ASIN only; with no product ids it answers nothing,
  because Audible has no listing of titles whose state changed.

## Acquire download path

`fetchTitle` (`guest_fetch_title`):

1. **Adrm** (default): `request_license` → `.aaxc` + voucher key/iv
2. On **000307** (no aaxc) or with the `widevine` setting on: Widevine via native L3 CDM
   - Audible returns a DASH MPD → one CENC **fragmented MP4** (AAC-LC and/or xHE-AAC)
   - optional **xHE-AAC** codec preference (the `xhe_aac` setting)
   - Mpeg fallback (plain mp3) when the server has no Widevine asset
3. Spatial/Atmos (Widevine **L1**, `ec+3`) is not available on desktop — acquire never requests it

CDM resolution (`src/cdm.rs`):

1. The operator's own file, from the `widevine_device` secret setting
   (base64). If it does not load, the fetch fails rather than asking the
   provider.
2. `widevine_b64` in the account's credentials.
3. A new L3 `.wvd` from a device file service: AudibleCdm, or the one whose
   address the `device_service_url` secret setting holds. The
   `device_service` setting turns this step off. The service is asked only
   when `accountPermissions` grants `device_service` for it by name
   (`AudibleCdm`, or the address's host and port); until then the fetch
   sends nothing and fails with `account_permission_needed`, and the host
   asks the account's owner. The guest signs one
   `GET /1.0/account/information`, which the provider replays, follows no
   redirect, and hands the file back as `widevine_b64` in the
   reply's `refreshedCredentials`. The host seals it with the account.

The guest process also remembers what it provisioned, per device
registration. Fetches running together share one request, and a fetch that
fails afterwards does not provision again on its retry.
