import { useState } from "react";
import { AccountMenu } from "@/components/AccountMenu";
import { AddBranchDialog } from "@/components/AddBranchDialog";
import { ActivityButton } from "@/components/ActivityButton";
import { AppNav, type AppNavProps } from "@/components/AppNav";
import { BookclerkLogo } from "@/components/BookclerkLogo";
import { NotificationBell } from "@/components/NotificationBell";
import { SIGN_OUT_FAILED } from "@/lib/api";
import { inAppClick } from "@/lib/links";
import { showActivityNav } from "@/lib/nav";

/**
 * The top of every signed-in page: the logo, the primary links (an
 * upright phone has them along the bottom instead), the library's
 * activity for those who run it, the notifications and the account menu.
 * A page's own actions sit beside its heading, not here.
 *
 * @param props - Nav props and the sign-out handler, which rejects when the
 *   library did not confirm the sign-out.
 */
export function AppTopBar({
  nav,
  onSignOut,
}: {
  nav: AppNavProps;
  onSignOut: () => void | Promise<void>;
}) {
  const [signOutFailed, setSignOutFailed] = useState(false);
  const [addingBranch, setAddingBranch] = useState(false);
  // The operator token alone has no user account, so no inbox and no branch
  // of its own: it adds one for a patron on their page in Settings.
  const isUser = nav.role != null && nav.role !== "operator";

  /** Signs out, and says so when the browser may still be signed in. */
  async function trySignOut() {
    setSignOutFailed(false);
    try {
      await onSignOut();
    } catch {
      setSignOutFailed(true);
    }
  }

  return (
    <>
      <div className="flex items-center justify-between gap-3">
        <div className="flex min-w-0 items-center gap-5 short:gap-3">
          <a
            href="/"
            aria-label="Go to start page"
            className="inline-flex shrink-0 rounded-md focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal"
            onClick={inAppClick(() => nav.onNavigate(nav.defaultView))}
          >
            <BookclerkLogo className="h-8 w-auto sm:h-9 short:h-7" />
          </a>
          <AppNav view={nav.view} onNavigate={nav.onNavigate} />
        </div>
        <div className="flex shrink-0 items-center gap-1.5 sm:gap-2">
          {showActivityNav(nav.role) ? (
            <ActivityButton view={nav.view} onNavigate={nav.onNavigate} />
          ) : null}
          {isUser ? <NotificationBell onNavigate={nav.onNavigate} /> : null}
          <AccountMenu
            nav={nav}
            onAddBranch={isUser ? () => setAddingBranch(true) : undefined}
            onSignOut={() => void trySignOut()}
          />
        </div>
      </div>

      {signOutFailed ? (
        <p className="mt-2 text-sm font-medium text-brick-text" role="alert">
          {SIGN_OUT_FAILED}
        </p>
      ) : null}
      {isUser ? (
        <AddBranchDialog open={addingBranch} onClose={() => setAddingBranch(false)} />
      ) : null}
    </>
  );
}
