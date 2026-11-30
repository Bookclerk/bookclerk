/**
 * Renders the branded layout to an HTML document with React Email's edge
 * renderer (the `workerd` export condition picks it when bundled), without
 * pretty-printing, so Prettier is never loaded.
 *
 * @module
 */

import { render } from "@react-email/render";
import { createElement } from "react";

import { BrandedMessage, type BrandedMessageProps } from "./components.tsx";

/**
 * Renders a branded message.
 *
 * @param props - What it shows.
 * @returns The HTML document, XHTML doctype first.
 */
export function renderBranded(props: BrandedMessageProps): Promise<string> {
  return render(createElement(BrandedMessage, props), { pretty: false });
}
