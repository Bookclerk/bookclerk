/**
 * Stories for {@link LibraryStoresView}: a library's stores on a clerk's
 * Accounts page, connected and not, while a browser sign-in is open, and
 * when the library does not let the person connect accounts or did not
 * answer.
 */
import type { Meta, StoryObj } from "@storybook/react-vite";
import { LibraryStoresView } from "./LibraryStoresSection";

const meta = {
  title: "Accounts/LibraryStores",
  component: LibraryStoresView,
  args: {
    library: "Riverside Library",
    stores: {
      may_connect: true,
      stores: [
        { id: "audible", name: "Audible", auth: "browser", signing_in: false },
        { id: "libro", name: "Libro.fm", auth: "password", signing_in: false },
      ],
      accounts: [
        { store: "audible", account_id: "amzn1.account.AE", label: "Riley", active: true },
        { store: "audible", account_id: "amzn1.account.AF", label: null, active: false },
      ],
    },
    error: null,
    notice: null,
    busy: false,
    signingIn: null,
    onConnect: () => {},
    onPassword: () => Promise.resolve(true),
    onReopen: () => {},
    onManage: () => {},
  },
} satisfies Meta<typeof LibraryStoresView>;

export default meta;

/** A story of a library's stores. */
type Story = StoryObj<typeof meta>;

/** One store with two accounts, one of them signed out, and one not connected. */
export const Connected: Story = {};

/** The person is signing in in the browser. */
export const SigningIn: Story = { args: { signingIn: "audible", busy: false } };

/** The library's administrator turned connecting off for the person. */
export const NotAllowed: Story = {
  args: { stores: { ...meta.args.stores, may_connect: false, accounts: [] } },
};

/** The library did not answer. */
export const Unreachable: Story = {
  args: { stores: null, error: "The library couldn't be reached. Try again later." },
};
