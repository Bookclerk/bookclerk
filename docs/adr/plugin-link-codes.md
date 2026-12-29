# ADR: Link codes for plugins

- **Status:** Accepted (2026-12-26)
- **Date:** 2026-12-26
- **Related:** [Plugin activity bindings](plugin-activity-bindings.md),
  [Plugin consent scopes](plugin-consent-scopes.md),
  [Event delivery model](event-delivery-model.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

A plugin that serves people elsewhere, such as a chat bot, must learn which
patron an account there belongs to. `env.PATRONS.linkUrl` does that with a
one-time address, and it leaves three gaps:

- The address starts with the library's public address. A library at home,
  with none, can't make one.
- The person has to start in the chat. Someone in the web app who wonders how
  to use the bot finds nothing there.
- A bot that one service hosts for many libraries doesn't know which library
  to ask for an address. The person is a stranger to it until they are
  linked.

There is a second thing to connect that isn't a person. A chat server that
many people share is tied to the library, and only an Administrator may
decide that.

## Decision

1. **The person starts in Bookclerk and types a code elsewhere.** The web app
   shows a code of eight characters, `7K3M-9QXT`, and where to type it. The
   characters are Crockford's base 32: capitals, small letters, spaces and
   hyphens don't matter, and `O`, `I` and `L` read as digits.
2. **There are two kinds.** A *patron's* code links the account it was typed
   from to the patron who made it. A *library's* code, which the operator or
   an Administrator makes, says that the plugin may connect the place it was
   typed in for everyone there. The plugin names the kind it expects, and a
   code of the other kind doesn't work, so a patron's code can never connect
   a place.
3. **A code is a short secret.** It works once, for ten minutes, for one
   plugin. A new one ends the last for the same person and plugin, and the
   next can be made after fifteen seconds. The library stores its SHA-256
   only. While a code works, the node that made it replaces it in logs and
   reports, as shown and in small letters. Another node doesn't know the
   code, so a plugin must not log what people type.
4. **The plugin learns the hash, never the code.** When a code is made, the
   host puts a message on a queue of the plugin's own with the code's kind,
   hash and end. A hosted bot can so recognize a code typed to it, and know
   which library it came from, without any library having told it a code. The
   message goes to that plugin alone, even when another consumes a queue of
   the same name. The
   plugin uses the code up with `env.PATRONS.redeemCode`, by the code or by
   its hash. The host decides whether it still works.
5. **The manifest says what the web app shows.** `[link_codes]` names the
   queue and, for each kind, what is connected and where to type the code.
   Bookclerk names no service of its own. The offer is there only while the
   plugin runs somewhere, consumes the queue and was allowed
   `patrons:write`.
6. **Linking stays the patron's own act.** As with `linkUrl`, an operator who
   acts as a patron can't make that patron's code, since the link would
   outlive the session. Links from both ways are the same links, listed and
   removed in the same place.

## Alternatives

- **The plugin makes the code, and the person types it in Bookclerk.** It
  needs no message to the plugin. But a hosted bot would still have to know
  the library first, and the person would go from the chat to the web app
  and find the right page there.
- **Sending the plugin the code itself.** Simpler to compare. A queue
  message is stored, retried and shown in tools for operators, and a hosted
  service would hold working codes of every library.
- **A longer code.** Nobody guesses one that works for ten minutes: there are
  about 10^12, a plugin has 60 calls a minute, and each guess has to hit a
  code that exists at that moment. Eight characters are easy to type on a
  phone.
- **An event for every subscriber.** A code concerns one plugin, and its hash
  is nobody else's business.

## Consequences

- A library without a public address can link accounts.
- Whoever types a code first uses it. The page says so, and the patron sees
  the linked account's name and can remove it.
- A hosted service that receives hashes can use up a code it knows the hash
  of. It could already act for every account linked through it, so this gives
  it no new power over a patron. An operator who approves such a plugin
  trusts its service.
- The hash of a code can be reversed by trying all codes. Within ten minutes
  that is possible for someone who can read the plugin's queue, and such a
  reader could use the plugin's access anyway. After that the code is
  worthless.
