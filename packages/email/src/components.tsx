/**
 * Bookclerk's branded mail layout as React Email components: the mark and
 * name, or the theme's logo, as a header, an index card with an optional eyebrow, the title, the
 * body, a fields table and a button, an optional introduction panel,
 * and a footer.
 *
 * Built for the edge renderer (`@react-email/render` with the `workerd`
 * condition) and bundled into each notifier plugin at build time; nothing
 * loads at run time and no remote asset is referenced. Every text prop is
 * escaped by React; only {@link BrandedMessageProps.bodyHtml}, which the
 * host renders and sanitizes, is inserted as HTML.
 *
 * @module
 */

import {
  Body,
  Button,
  Column,
  Container,
  Head,
  Html,
  Img,
  Link,
  Preview,
  Row,
  Section,
  Text,
} from "react-email";
import type { CSSProperties, ReactNode } from "react";

import { MARK_CONTENT_ID } from "./ids.ts";
import { CLASSIC_THEME, CONTENT_WIDTH, LOGO_HEIGHT, type EmailTheme } from "./theme.ts";

/** One row of the fields table. */
export interface Field {
  /** Label. */
  readonly name: string;
  /** Value. */
  readonly value: string;
}

/** A link with its text. */
export interface LinkSpec {
  /** Absolute URL. */
  readonly href: string;
  /** What it says. */
  readonly text: string;
}

/** The introduction panel for recipients who may not know Bookclerk. */
export interface Intro {
  /** Heading. */
  readonly title: string;
  /** One paragraph. */
  readonly text: string;
  /** Where to learn more. */
  readonly link: LinkSpec;
}

/** What the branded layout shows. */
export interface BrandedMessageProps {
  /** Document language, a BCP 47 tag. */
  readonly lang: string;
  /** The heading on the card (also the document title). */
  readonly title: string;
  /** The inbox preview line. */
  readonly preview: string;
  /** Who it is from, shown above the title; omitted when empty. */
  readonly eyebrow?: string | undefined;
  /** Body paragraphs; plain text, with line breaks kept. */
  readonly paragraphs?: readonly string[] | undefined;
  /** Body as HTML the host rendered and sanitized; replaces `paragraphs`. */
  readonly bodyHtml?: string | undefined;
  /** The fields table; omitted when empty. */
  readonly fields: readonly Field[];
  /** The button; omitted when absent. */
  readonly button?: LinkSpec | undefined;
  /** The introduction panel; omitted when absent. */
  readonly intro?: Intro | undefined;
  /** The footer: text and links, in order. */
  readonly footer: readonly (string | LinkSpec)[];
  /** The library's look; the classic one when absent. */
  readonly theme?: EmailTheme | undefined;
}

/**
 * The style of body text, which the other text styles start from.
 *
 * @param theme - The library's look.
 * @returns The style.
 */
function bodyText(theme: EmailTheme): CSSProperties {
  return {
    color: theme.text,
    fontFamily: theme.bodyFont,
    fontSize: "15px",
    lineHeight: "1.55",
    margin: 0,
    padding: "6px 28px",
  };
}

/**
 * Plain text with its line breaks kept.
 *
 * @param props - The text.
 * @param props.value - Text whose `\n` become line breaks.
 * @returns The fragments.
 */
function Lines({ value }: { readonly value: string }): ReactNode {
  const parts = value.split("\n");
  return parts.map((part, i) => (
    // Fragments of one string never reorder, so the index is a stable key.
    // eslint-disable-next-line react/no-array-index-key
    <span key={i}>
      {part}
      {i + 1 < parts.length ? <br /> : null}
    </span>
  ));
}

/**
 * The footer's text with its links.
 *
 * @param props - The parts.
 * @param props.parts - Text and links, in order.
 * @param props.color - The links' colour.
 * @returns The footer paragraph's content.
 */
function FooterParts({
  parts,
  color,
}: {
  readonly parts: readonly (string | LinkSpec)[];
  readonly color: string;
}): ReactNode {
  return parts.map((part, i) =>
    typeof part === "string" ? (
      // eslint-disable-next-line react/no-array-index-key
      <span key={i}>{part}</span>
    ) : (
      // eslint-disable-next-line react/no-array-index-key
      <Link key={i} href={part.href} style={{ color, textDecoration: "underline" }}>
        {part.text}
      </Link>
    ),
  );
}

/**
 * The header: the theme's logo, or the Bookclerk mark and name. Both are the
 * image the message carries under {@link MARK_CONTENT_ID}.
 *
 * @param props - The look.
 * @param props.theme - The library's look.
 * @returns The header's line.
 */
function Header({ theme }: { readonly theme: EmailTheme }): ReactNode {
  const { logo } = theme;
  const image: CSSProperties = { display: "inline-block", verticalAlign: "middle", border: 0 };
  return (
    <Text
      style={{
        ...bodyText(theme),
        padding: "0 28px",
        fontFamily: theme.headingFont,
        fontSize: "19px",
        fontWeight: 700,
      }}
    >
      {logo !== undefined ? (
        <Img
          src={`cid:${MARK_CONTENT_ID}`}
          width={String(logo.width)}
          height={String(logo.height)}
          alt={logo.alt}
          style={image}
        />
      ) : (
        <>
          <Img
            src={`cid:${MARK_CONTENT_ID}`}
            width={String(LOGO_HEIGHT)}
            height={String(LOGO_HEIGHT)}
            alt=""
            style={{ ...image, marginRight: "10px" }}
          />
          Bookclerk
        </>
      )}
    </Text>
  );
}

/**
 * The branded message.
 *
 * @param props - What it shows.
 * @returns The document.
 */
export function BrandedMessage(props: BrandedMessageProps): ReactNode {
  const theme = props.theme ?? CLASSIC_THEME;
  const text = bodyText(theme);
  const corners = `${theme.cornerRadiusPx}px`;
  const cell: CSSProperties = {
    padding: "6px 12px 6px 0",
    borderTop: `1px solid ${theme.line}`,
    fontWeight: 600,
    verticalAlign: "top",
    textAlign: "left",
  };
  return (
    <Html lang={props.lang} dir="ltr">
      <Head>
        <title>{props.title}</title>
      </Head>
      <Preview useTitleTag={false}>{props.preview}</Preview>
      <Body
        style={{ backgroundColor: theme.page, margin: 0, padding: 0, fontFamily: theme.bodyFont }}
      >
        <Container style={{ maxWidth: `${CONTENT_WIDTH}px`, width: "100%" }}>
          <Section style={{ padding: "24px 0 12px" }}>
            <Header theme={theme} />
          </Section>
          <Section
            style={{
              backgroundColor: theme.card,
              borderTop: `4px solid ${theme.accent}`,
              borderRadius: corners,
              padding: "20px 0 24px",
            }}
          >
            {props.eyebrow !== undefined && props.eyebrow !== "" ? (
              <Text
                style={{
                  ...text,
                  color: theme.mutedText,
                  fontSize: "13px",
                  fontWeight: 600,
                  padding: "4px 28px 0",
                }}
              >
                {props.eyebrow}
              </Text>
            ) : null}
            <Text
              style={{
                ...text,
                fontFamily: theme.headingFont,
                fontSize: "23px",
                fontWeight: 700,
                lineHeight: "1.25",
                padding: "6px 28px 12px",
              }}
            >
              {props.title}
            </Text>
            {props.bodyHtml !== undefined ? (
              <div style={text} dangerouslySetInnerHTML={{ __html: props.bodyHtml }} />
            ) : (
              (props.paragraphs ?? []).map((paragraph, i) => (
                // eslint-disable-next-line react/no-array-index-key
                <Text key={i} style={text}>
                  <Lines value={paragraph} />
                </Text>
              ))
            )}
            {props.fields.length > 0 ? (
              <Section style={{ padding: "10px 28px" }}>
                <table
                  role="presentation"
                  cellPadding={0}
                  cellSpacing={0}
                  style={{
                    width: "100%",
                    borderCollapse: "collapse",
                    color: theme.text,
                    fontFamily: theme.bodyFont,
                    fontSize: "14px",
                    lineHeight: "1.4",
                  }}
                >
                  <tbody>
                    {props.fields.map((field, i) => (
                      // eslint-disable-next-line react/no-array-index-key
                      <tr key={i}>
                        <th align="left" style={cell}>
                          {field.name}
                        </th>
                        <td style={{ ...cell, padding: "6px 0", fontWeight: 400 }}>
                          {field.value}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </Section>
            ) : null}
            {props.button !== undefined ? (
              <Section style={{ padding: "16px 28px 8px" }}>
                <Button
                  href={props.button.href}
                  style={{
                    backgroundColor: theme.buttonBackground,
                    color: theme.buttonText,
                    fontFamily: theme.bodyFont,
                    fontSize: "15px",
                    fontWeight: 600,
                    borderRadius: corners,
                    padding: "13px 22px",
                  }}
                >
                  {props.button.text}
                </Button>
              </Section>
            ) : null}
          </Section>
          {props.intro !== undefined ? (
            <>
              <Row>
                <Column style={{ height: "14px", lineHeight: "14px", fontSize: "1px" }}>
                  &nbsp;
                </Column>
              </Row>
              <Section
                style={{
                  backgroundColor: theme.panel,
                  borderRadius: corners,
                  padding: "14px 0 16px",
                }}
              >
                <Text
                  style={{
                    ...text,
                    fontFamily: theme.headingFont,
                    fontSize: "17px",
                    fontWeight: 700,
                    padding: "4px 28px 2px",
                  }}
                >
                  {props.intro.title}
                </Text>
                <Text style={{ ...text, fontSize: "14px", padding: "4px 28px" }}>
                  {props.intro.text}
                </Text>
                <Text style={{ ...text, fontSize: "14px", fontWeight: 600, padding: "4px 28px" }}>
                  <Link
                    href={props.intro.link.href}
                    style={{ color: theme.text, textDecoration: "underline" }}
                  >
                    {props.intro.link.text}
                  </Link>
                </Text>
              </Section>
            </>
          ) : null}
          <Section style={{ padding: "16px 0 28px" }}>
            <Text style={{ ...text, color: theme.mutedText, fontSize: "12px", padding: "0 28px" }}>
              <FooterParts parts={props.footer} color={theme.mutedText} />
            </Text>
          </Section>
        </Container>
      </Body>
    </Html>
  );
}
