import { type ReactNode, useState } from "react";
import { ClerkSignInForm } from "@/components/ClerkCardsPanel";
import { DiagnosticsSetupStep } from "@/components/DiagnosticsSettings";
import { JoinShell } from "@/components/JoinShell";
import { JoinWizard } from "@/components/JoinWizard";
import { RecoveryCopySetupStep } from "@/components/RecoveryCopy";
import { Button } from "@/components/ui/button";
import { isDesktopWindow } from "@/lib/desktop";

/** Props for {@link WelcomeScreen}. */
export interface WelcomeScreenProps {
  /** Suggested branch name for Join a library, and this computer's name for a library card. */
  defaultBranchName?: string;
  /** "Start a new library": carry on to the first-run setup. */
  onStartNew: () => void;
  /** An invite joined this install to a library. */
  onJoined: () => void;
  /** Whether the app runs in the desktop window (defaults to detecting it). */
  desktop?: boolean;
}

/** The choice the welcome screen shows before any setup step. */
type WelcomeChoice = "kind" | "clerk" | "branch" | "join";

/** Props for {@link ChoiceCard}. */
interface ChoiceCardProps {
  /** What the choice is called. */
  title: string;
  /** What choosing it means for this install. */
  children: ReactNode;
  /** The person chose it. */
  onChoose: () => void;
}

/** One of two ways to set up, as a card the size of its text. */
function ChoiceCard({ title, children, onChoose }: ChoiceCardProps) {
  return (
    <button
      type="button"
      className="space-y-1 rounded-md border border-ink/15 bg-paper p-4 text-left transition-colors hover:border-teal hover:bg-teal/5"
      onClick={onChoose}
    >
      <span className="block font-semibold text-ink">{title}</span>
      <span className="block text-sm text-ink/70">{children}</span>
    </button>
  );
}

/**
 * First start of a fresh install (operator only): start a new library, or
 * join an existing one as a branch. Either way the install then asks what
 * diagnostics it may share (both switches start off) before carrying on.
 *
 * Starting a library in the desktop window then asks for a recovery copy
 * of the library key, which the window keeps in the OS keychain where no
 * backup of the library folder reaches it. The step can be skipped after a
 * warning; Settings → Address and safety reminds the operator until a copy is
 * saved.
 *
 * The desktop window first asks what this computer is, since only there is
 * someone in front of the screen. A **clerk** signs in to a library with a
 * library card (the library's address, then signing in as a patron there;
 * the library sends the browser back to `/clerk/callback`): it shows the
 * books there and runs none of the library's work. A **branch** then gets
 * the two choices a server has.
 */
export function WelcomeScreen({
  defaultBranchName,
  onStartNew,
  onJoined,
  desktop = isDesktopWindow(),
}: WelcomeScreenProps) {
  const [choice, setChoice] = useState<WelcomeChoice>(desktop ? "kind" : "branch");
  const [joinedTo, setJoinedTo] = useState<string | null>(null);
  const [startingNew, setStartingNew] = useState(false);
  const [diagnosticsDone, setDiagnosticsDone] = useState(false);
  const [askingRecovery, setAskingRecovery] = useState(false);
  const here = desktop ? "computer" : "server";

  if (startingNew && askingRecovery) {
    return (
      <JoinShell
        title="Save a recovery copy of your library key"
        lead="This computer keeps the key that protects your store sign-ins and secrets in its keychain, so backups of the library folder don't include it. Save a copy, wrapped with a password, somewhere off this computer."
      >
        <RecoveryCopySetupStep onDone={onStartNew} />
      </JoinShell>
    );
  }

  if (startingNew) {
    return (
      <JoinShell
        title="Help improve Bookclerk"
        lead={`Choose what this ${here} may share with the Bookclerk maintainers. Nothing is shared unless you turn it on.`}
      >
        <DiagnosticsSetupStep
          continueLabel={desktop ? "Continue" : "Continue to set up the Owner"}
          onDone={desktop ? () => setAskingRecovery(true) : onStartNew}
        />
      </JoinShell>
    );
  }

  if (joinedTo && !diagnosticsDone) {
    return (
      <JoinShell
        title="Help improve Bookclerk"
        lead={
          <>
            This {here} is now a branch of <strong>{joinedTo}</strong>. Choose what it may share
            with the Bookclerk maintainers. Nothing is shared unless you turn it on.
          </>
        }
      >
        <DiagnosticsSetupStep continueLabel="Continue" onDone={() => setDiagnosticsDone(true)} />
      </JoinShell>
    );
  }

  if (joinedTo) {
    return (
      <JoinShell
        title="Connected"
        lead={
          <>
            This {here} is now a branch of <strong>{joinedTo}</strong>. The library's plugins ask
            before they run here; approve them under Settings → Branches.
          </>
        }
      >
        <Button type="button" onClick={onJoined}>
          Open Settings → Branches
        </Button>
      </JoinShell>
    );
  }

  if (choice === "kind") {
    return (
      <JoinShell title="Welcome to Bookclerk" lead="What should this computer be?">
        <div className="grid gap-3 sm:grid-cols-2">
          <ChoiceCard title="A clerk" onChoose={() => setChoice("clerk")}>
            Sign in to a library that runs somewhere else, and browse and play its books here. When
            you close the window, Bookclerk closes.
          </ChoiceCard>
          <ChoiceCard title="A branch" onChoose={() => setChoice("branch")}>
            Keep a library on this computer. It keeps running when you close the window, and starts
            when you sign in to the computer.
          </ChoiceCard>
        </div>
        <p className="text-sm text-ink/70">
          Not sure? Choose a clerk if someone already gave you an account on their library. You can
          make this computer a branch later.
        </p>
      </JoinShell>
    );
  }

  if (choice === "clerk") {
    return (
      <JoinShell
        title="Sign in to your library"
        lead="Enter your library's address, with its port if it has one, then sign in with your account there. This computer gets a library card: it shows the library's books, yours marked, and runs none of its work."
      >
        <ClerkSignInForm defaultName={defaultBranchName ?? ""} />
        <div className="mt-6 border-t border-ink/10 pt-4">
          <Button type="button" variant="secondary" onClick={() => setChoice("kind")}>
            Back
          </Button>
        </div>
      </JoinShell>
    );
  }

  if (choice === "join") {
    return (
      <JoinShell
        title="Join a library"
        lead={`This ${here} becomes a branch: it keeps its own database and its own operator, and runs work the library sends it for your accounts. You approve each of the library's plugins here.`}
      >
        <JoinWizard
          defaultBranchName={defaultBranchName}
          onJoined={(origin) => setJoinedTo(origin)}
          onCancel={() => setChoice("branch")}
        />
      </JoinShell>
    );
  }

  return (
    <JoinShell
      title={desktop ? "Set up a branch" : "Welcome to Bookclerk"}
      lead={desktop ? "Which library is it for?" : "How should this server start?"}
    >
      <div className="grid gap-3 sm:grid-cols-2">
        <ChoiceCard title="Start a new library" onChoose={() => setStartingNew(true)}>
          Set up the first Owner, then add your store accounts.
        </ChoiceCard>
        <ChoiceCard title="Join a library" onChoose={() => setChoice("join")}>
          Add this {here} as a branch of a library you already use.
        </ChoiceCard>
      </div>
      {desktop ? (
        <Button type="button" variant="secondary" onClick={() => setChoice("kind")}>
          Back
        </Button>
      ) : null}
    </JoinShell>
  );
}
