import type { Meta, StoryObj } from "@storybook/react-vite";
import { DeliveryLogView } from "@/components/DeliveryLog";
import { outcomeWords } from "@/lib/deliveries";

const AT = "2026-12-01T09:30:00+00:00";

const meta = {
  component: DeliveryLogView,
  args: {
    reports: false,
    error: null,
    busy: false,
    entries: [
      {
        id: "1",
        title: "Invitation",
        to: "Robin",
        at: AT,
        outcome: outcomeWords({ state: "accepted", attempts: 1, reason: null, report: null }),
        recipients: [],
      },
      {
        id: "2",
        title: "A scan failed",
        to: null,
        at: AT,
        outcome: outcomeWords({ state: "accepted", attempts: 1, reason: null, report: null }),
        recipients: [
          { label: "a***@example.org", state: "accepted", code: null, report: null },
          { label: "b***@example.org", state: "rejected", code: "550 5.1.1", report: null },
        ],
      },
      {
        id: "3",
        title: "Email check",
        to: "Sam",
        at: AT,
        outcome: outcomeWords({
          state: "accepted",
          attempts: 1,
          reason: null,
          report: { kind: "bounced", code: "5.1.1", at: AT },
        }),
        recipients: [],
      },
    ],
  },
} satisfies Meta<typeof DeliveryLogView>;

export default meta;
type Story = StoryObj<typeof meta>;

/** A mail server that reports nothing after it takes a message. */
export const NoReports: Story = {};

/** A service that reports what became of each message. */
export const WithReports: Story = { args: { reports: true } };

/** Nothing sent yet. */
export const Empty: Story = { args: { entries: [] } };
