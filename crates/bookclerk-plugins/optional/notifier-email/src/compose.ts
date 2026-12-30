/**
 * Turns a rendered notification into an email, with no I/O of its own.
 *
 * The host renders the message (title, plain text, optional minimal HTML,
 * fields and a link built from the library's public origin). This module
 * lays those out as a plain-text body and a branded HTML body, rendered
 * with React Email from `@bookclerk/email`'s layout so it renders alike in
 * Outlook, Gmail and Apple Mail, in the look the host sends with the
 * message, with the logo inside the message
 * rather than fetched; then hands them to `buildMessage`.
 *
 * @module
 */

import type { MessageTheme, NotificationMessage } from "@bookclerk/plugin-sdk/workerd";
import type { BrandedMessageProps, LinkSpec } from "@bookclerk/email/components";
import { MARK_CONTENT_ID } from "@bookclerk/email/ids";
import { MARK_IMAGE, markPng } from "@bookclerk/email/mark";
import {
  buildMessage,
  escapeHtml,
  isListUnsubscribeUrl,
  messageId,
  trimWhiteSpace,
  type InlineImage,
} from "@bookclerk/email/mime";
import { BOOKCLERK_SITE, type EmailTheme, logoSize } from "@bookclerk/email/theme";

/** Renders the branded layout to HTML; `@bookclerk/email/render` in the guest. */
export type BrandedRenderer = (props: BrandedMessageProps) => Promise<string>;

/** Who sends one email, and to whom. */
export interface Envelope {
  /** Sender address, checked. */
  readonly from: string;
  /** Sender display name; may be empty. */
  readonly fromName: string;
  /** Recipient addresses, checked. */
  readonly to: readonly string[];
  /** Host id of the destination, part of the stable `Message-ID`. */
  readonly destinationId: string;
  /** When it is sent, as an RFC 5322 date. */
  readonly date: string;
  /** MIME boundary. */
  readonly boundary: string;
  /** The library's look, checked by the host; the classic one when unset. */
  readonly theme?: MessageTheme | undefined;
}

/** A message's look and the image its header shows. */
interface Look {
  /** Colours, fonts and logo size; `undefined` for the classic look. */
  readonly theme: EmailTheme | undefined;
  /** The logo, or the Bookclerk mark. */
  readonly image: InlineImage;
}

/**
 * The look to lay a message out in. The host leaves `revision` empty when it
 * gives none, and sends the logo's bytes only when the theme has one.
 *
 * @param theme - The look the host sent.
 * @returns The layout's look and the image to send with it.
 */
function lookOf(theme: MessageTheme | undefined): Look {
  const mark: InlineImage = { ...MARK_IMAGE, bytes: markPng() };
  if (theme === undefined || theme.revision === "") return { theme: undefined, image: mark };
  const { revision: _revision, name: _name, logo, ...values } = theme;
  if (logo.png.byteLength === 0) return { theme: values, image: mark };
  return {
    theme: { ...values, logo: { ...logoSize(logo.width, logo.height), alt: logo.alt } },
    image: {
      contentId: MARK_CONTENT_ID,
      contentType: "image/png",
      filename: "logo.png",
      bytes: logo.png,
    },
  };
}

/** The notification type the host gives invite mail: its recipient may not know Bookclerk yet, so it carries the introduction. */
export const INVITE_TYPE = "account_invite";

/** The field an invite names the Administrator who sent it in. */
export const INVITED_BY_FIELD = "Invited by";

/** The introduction's heading, for recipients who may not know Bookclerk. */
export const INTRO_TITLE = "New to Bookclerk?";

/** The introduction, in both parts. */
export const INTRO_TEXT =
  "Bookclerk is a home for audiobooks. It gathers the books bought from multiple audiobook storefronts into one library that runs on its owner's own computer. With your sign-in you can browse the shelves, listen in your browser and keep your own wishlist. It's free and open source.";

/** The footer's closing sentence, in both parts. */
const FOOTER_NOTE = "This is an automatic message.";

/** Most characters of the inbox preview line taken from the text. */
const PREVIEW_CHARS = 140;

/**
 * Whether a message carries the introduction: only invites do.
 *
 * @param message - The rendered message.
 * @returns True for an invite.
 */
function introducesBookclerk(message: NotificationMessage): boolean {
  return message.notificationType === INVITE_TYPE;
}

/**
 * Whether a From name names a library rather than just the product (empty
 * or `Bookclerk`, which the header already shows).
 *
 * @param sender - The From name.
 * @returns True when it names a library.
 */
function namesLibrary(sender: string): boolean {
  const name = trimWhiteSpace(sender);
  return name !== "" && !/^bookclerk$/i.test(name);
}

/**
 * The message as this sender words it. An invite's subject names the
 * library by the From name (`Alex has invited you to Riverside Library`)
 * instead of the host's generic `a Bookclerk library`, and its `Invited by`
 * field is left out because the subject already names them. Every other
 * message is returned as it is.
 *
 * @param message - The rendered message.
 * @param sender - The From name, which names the library.
 * @returns The worded message.
 */
export function wordedFor(message: NotificationMessage, sender: string): NotificationMessage {
  if (!introducesBookclerk(message)) return message;
  const inviterField = message.fields.find((field) => field.name === INVITED_BY_FIELD);
  const inviter = inviterField === undefined ? "" : trimWhiteSpace(inviterField.value);
  const worded: NotificationMessage = {
    ...message,
    fields: message.fields.filter((field) => field.name !== INVITED_BY_FIELD),
  };
  if (namesLibrary(sender)) {
    const library = trimWhiteSpace(sender);
    worded.title =
      inviter !== "" ? `${inviter} has invited you to ${library}` : `You're invited to ${library}`;
  }
  return worded;
}

/**
 * The host part of a link (`library.example.com`, with a port when one is
 * given), for the footer's link to the library's home page; `undefined`
 * when the link has no `scheme://host`.
 *
 * @param link - An absolute URL.
 * @returns The host.
 */
export function linkHost(link: string): string | undefined {
  const sep = link.indexOf("://");
  if (sep < 0) return undefined;
  const rest = link.slice(sep + 3);
  const authority = rest.split(/[/?#]/)[0] ?? "";
  const at = authority.lastIndexOf("@");
  const host = at < 0 ? authority : authority.slice(at + 1);
  return host === "" ? undefined : host;
}

/**
 * The library's home page, when the host gave one.
 *
 * @param message - The rendered message.
 * @returns The trimmed origin, or `undefined`.
 */
function libraryHome(message: NotificationMessage): string | undefined {
  if (message.libraryOrigin === undefined) return undefined;
  const origin = trimWhiteSpace(message.libraryOrigin);
  return linkHost(origin) === undefined ? undefined : origin;
}

/**
 * The label of the link button: short, naming the library it opens (`Open
 * Riverside Library`), or `Open your library` when the From name is just
 * the product's. The plain-text part keeps the full URL beside it.
 *
 * @param sender - The From name, which names the library.
 * @returns The label.
 */
export function linkLabel(sender: string): string {
  return namesLibrary(sender) ? `Open ${trimWhiteSpace(sender)}` : "Open your library";
}

/**
 * The footer under every message as plain text: who sent it (the library's
 * home page when the host gave one) and Bookclerk's site. The HTML footer
 * says the same words, which spam filters compare.
 *
 * @param message - The rendered message.
 * @returns The footer.
 */
export function plainFooter(message: NotificationMessage): string {
  const home = libraryHome(message);
  const sent =
    home === undefined
      ? `Sent by your library with Bookclerk (${BOOKCLERK_SITE}). ${FOOTER_NOTE}`
      : `Sent by your library at ${home} with Bookclerk (${BOOKCLERK_SITE}). ${FOOTER_NOTE}`;
  const unsubscribe = unsubscribeLink(message);
  return unsubscribe === undefined ? sent : `${sent}\n${UNSUBSCRIBE_TEXT}: ${unsubscribe}`;
}

/** The footer's unsubscribe line, before the link. */
const UNSUBSCRIBE_TEXT = "Stop getting these notifications at this address";

/**
 * The message's one-click unsubscribe link, when the host gave one that
 * fits a `List-Unsubscribe` header; the footer links to the same URL.
 *
 * @param message - The rendered message.
 * @returns The URL, or `undefined`.
 */
export function unsubscribeLink(message: NotificationMessage): string | undefined {
  const url = message.unsubscribeUrl;
  return url !== undefined && isListUnsubscribeUrl(url) ? url : undefined;
}

/**
 * The HTML footer's parts: the same words as {@link plainFooter}, with the
 * library's host and Bookclerk as links.
 *
 * @param message - The rendered message.
 * @returns Text and links, in order.
 */
function footerParts(message: NotificationMessage): (string | LinkSpec)[] {
  const bookclerk: LinkSpec = { href: BOOKCLERK_SITE, text: "Bookclerk" };
  const home = libraryHome(message);
  const parts: (string | LinkSpec)[] =
    home === undefined
      ? ["Sent by your library with ", bookclerk, `. ${FOOTER_NOTE}`]
      : [
          "Sent by your library at ",
          { href: home, text: linkHost(home) ?? home },
          " with ",
          bookclerk,
          `. ${FOOTER_NOTE}`,
        ];
  const unsubscribe = unsubscribeLink(message);
  if (unsubscribe !== undefined)
    parts.push(" ", { href: unsubscribe, text: UNSUBSCRIBE_TEXT }, ".");
  return parts;
}

/**
 * Removes trailing Unicode white space (Rust's `trim_end`).
 *
 * @param text - Any text.
 * @returns The text without trailing white space.
 */
function trimEnd(text: string): string {
  return text.replace(
    /[\t-\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+$/u,
    "",
  );
}

/**
 * The plain-text body: the text, then each field on its own line, then the
 * link under its short label when the text does not already hold it, then
 * the introduction for invites, then the footer after a signature
 * separator.
 *
 * @param message - The rendered message.
 * @param sender - The From name, the library's name in the link's label.
 * @returns The body.
 */
export function plainBody(message: NotificationMessage, sender: string): string {
  const parts = [trimEnd(message.text)];
  if (message.fields.length > 0)
    parts.push(message.fields.map((field) => `${field.name}: ${field.value}`).join("\n"));
  if (message.link !== undefined && !message.text.includes(message.link))
    parts.push(`${linkLabel(sender)}: ${message.link}`);
  if (introducesBookclerk(message))
    parts.push(`${INTRO_TITLE}\n${INTRO_TEXT}\nLearn more at bookclerk.app: ${BOOKCLERK_SITE}`);
  return `${parts.filter((part) => part !== "").join("\n\n")}\n\n-- \n${plainFooter(message)}\n`;
}

/**
 * The message's text as paragraphs: one per blank-line block, trimmed,
 * with single line breaks kept as `\n`.
 *
 * @param text - Plain text.
 * @returns The paragraphs.
 */
export function textParagraphs(text: string): string[] {
  const blocks: string[] = [];
  let current: string[] = [];
  for (const line of text.replace(/\r\n/g, "\n").split("\n")) {
    if (trimWhiteSpace(line) === "") {
      if (current.length > 0) blocks.push(current.join("\n"));
      current = [];
    } else {
      current.push(line);
    }
  }
  if (current.length > 0) blocks.push(current.join("\n"));
  return blocks.map((block) => trimWhiteSpace(block));
}

/**
 * The inbox preview line: the text's first characters on one line.
 *
 * @param text - Plain text.
 * @returns At most {@link PREVIEW_CHARS} characters, with `…` when cut.
 */
export function preview(text: string): string {
  const flat = text
    .split(/[\t-\r \u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+/u)
    .filter((w) => w !== "")
    .join(" ");
  const chars = Array.from(flat);
  return chars.length > PREVIEW_CHARS ? `${chars.slice(0, PREVIEW_CHARS).join("")}…` : flat;
}

/**
 * What the branded layout shows for a message.
 *
 * @param message - The rendered (worded) message.
 * @param sender - The From name, shown at the top of the card.
 * @param theme - The library's look; the classic one when unset.
 * @returns The layout's props.
 */
export function brandedProps(
  message: NotificationMessage,
  sender: string,
  theme?: EmailTheme,
): BrandedMessageProps {
  const body =
    message.html !== undefined
      ? message.html
      : textParagraphs(message.text).map(escapeHtml).join("\n");
  const showButton = message.link !== undefined && !body.includes(escapeHtml(message.link));
  return {
    lang: "en",
    title: message.title,
    preview: preview(message.text),
    eyebrow: namesLibrary(sender) ? trimWhiteSpace(sender) : undefined,
    paragraphs: message.html === undefined ? textParagraphs(message.text) : undefined,
    bodyHtml: message.html,
    fields: message.fields.map((field) => ({ name: field.name, value: field.value })),
    button:
      showButton && message.link !== undefined
        ? { href: message.link, text: linkLabel(sender) }
        : undefined,
    intro: introducesBookclerk(message)
      ? {
          title: INTRO_TITLE,
          text: INTRO_TEXT,
          link: { href: BOOKCLERK_SITE, text: "Learn more at bookclerk.app" },
        }
      : undefined,
    footer: footerParts(message),
    theme,
  };
}

/**
 * The plain HTML body, used when the branded layout cannot be rendered:
 * the content, the fields as a table, the link under its short label and
 * the unsubscribe link when there is one, in
 * a minimal document with a language and a title.
 *
 * @param message - The rendered message.
 * @param sender - The From name, the library's name in the link's label.
 * @returns The document.
 */
export function simpleHtml(message: NotificationMessage, sender: string): string {
  const content =
    message.html ??
    textParagraphs(message.text)
      .map((p) => `<p>${escapeHtml(p).replace(/\n/g, "<br>")}</p>`)
      .join("\n");
  const rows = message.fields.map(
    (field) =>
      `<tr><th align="left">${escapeHtml(field.name)}</th><td>${escapeHtml(field.value)}</td></tr>`,
  );
  const table = rows.length === 0 ? "" : `\n<table cellpadding="4">\n${rows.join("\n")}\n</table>`;
  const link =
    message.link !== undefined && !content.includes(escapeHtml(message.link))
      ? `\n<p><a href="${escapeHtml(message.link)}">${escapeHtml(linkLabel(sender))}</a></p>`
      : "";
  const unsubscribe = unsubscribeLink(message);
  const stop =
    unsubscribe === undefined
      ? ""
      : `\n<p><a href="${escapeHtml(unsubscribe)}">${UNSUBSCRIBE_TEXT}</a></p>`;
  return `<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>${escapeHtml(message.title)}</title></head>\n<body>\n${content}${table}${link}${stop}\n</body></html>\n`;
}

/**
 * An HTML document with the message's open image at the end of its body,
 * when the host asked for one. It is 1 by 1 pixel, says nothing to a screen
 * reader and is the last thing in the message, so a mail app that blocks it
 * shows the message unchanged.
 *
 * @param html - The document.
 * @param message - The rendered message.
 * @returns The document, with the image when there is one to show.
 */
export function withOpenImage(html: string, message: NotificationMessage): string {
  const url = message.openImageUrl;
  const end = html.lastIndexOf("</body>");
  if (url === undefined || url === "" || end === -1) return html;
  const image = `<img src="${escapeHtml(url)}" alt="" width="1" height="1" style="display:block;border:0">`;
  return html.slice(0, end) + image + html.slice(end);
}

/**
 * The HTML body and whether it shows the logo: the branded layout, or
 * {@link simpleHtml} when rendering fails.
 *
 * @param message - The rendered message.
 * @param sender - The From name.
 * @param render - The branded renderer.
 * @param theme - The library's look; the classic one when unset.
 * @returns The HTML and whether it is branded.
 */
export async function htmlBody(
  message: NotificationMessage,
  sender: string,
  render: BrandedRenderer,
  theme?: EmailTheme,
): Promise<{ html: string; branded: boolean }> {
  try {
    const html = await render(brandedProps(message, sender, theme));
    return { html: withOpenImage(html, message), branded: true };
  } catch {
    return { html: withOpenImage(simpleHtml(message, sender), message), branded: false };
  }
}

/**
 * Builds the whole email for one destination.
 *
 * @param message - The rendered message.
 * @param envelope - Sender, recipients and the per-send values.
 * @param render - The branded renderer.
 * @returns The message, ready for DATA (before dot-stuffing).
 */
export async function compose(
  message: NotificationMessage,
  envelope: Envelope,
  render: BrandedRenderer,
): Promise<string> {
  const worded = wordedFor(message, envelope.fromName);
  const text = plainBody(worded, envelope.fromName);
  const look = lookOf(envelope.theme);
  const { html, branded } = await htmlBody(worded, envelope.fromName, render, look.theme);
  return buildMessage({
    from: envelope.from,
    fromName: envelope.fromName,
    to: envelope.to,
    subject: worded.title,
    text,
    html,
    images: branded ? [look.image] : [],
    messageId: messageId(worded.notificationId, envelope.destinationId, envelope.from),
    date: envelope.date,
    boundary: envelope.boundary,
    listUnsubscribe: unsubscribeLink(worded),
  });
}
