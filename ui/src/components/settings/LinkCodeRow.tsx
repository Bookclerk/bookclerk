import { useCallback, useEffect, useState } from "react";
import { useNow } from "@/components/settings/useNow";
import { Button } from "@/components/ui/button";
import type { LinkCode, LinkCodeOffer } from "@/lib/connectedServices";
import { formatCountdown, joinErrorMessage } from "@/lib/join";

/** How often the page looks whether a code was used, in milliseconds. */
const WATCH_MS = 4_000;

/**
 * A code, where to type it and how long it works.
 *
 * @param props - `onWatch`, called every few seconds while the code works,
 *   answers true once it was used; `onUsed` is told so.
 */
function ShownCode({
  made,
  hint,
  onWatch,
  onUsed,
}: {
  made: LinkCode;
  hint: string;
  onWatch?: () => Promise<boolean>;
  onUsed: () => void;
}) {
  const now = useNow(1000);
  const works = Date.parse(made.expires_at) > now;

  useEffect(() => {
    if (!works || !onWatch) return;
    let ended = false;
    let timer = 0;
    const look = async () => {
      // A read that fails is tried again; the code may still be used.
      const used = await onWatch().catch(() => false);
      if (ended) return;
      if (used) onUsed();
      else timer = window.setTimeout(() => void look(), WATCH_MS);
    };
    timer = window.setTimeout(() => void look(), WATCH_MS);
    return () => {
      ended = true;
      window.clearTimeout(timer);
    };
  }, [works, onWatch, onUsed]);

  return (
    <div className="space-y-1.5 rounded-xl bg-ink/5 px-4.5 py-3.5">
      <div role="status">
        {works ? (
          <>
            <p className="select-all font-mono text-2xl font-semibold tracking-wider text-ink">
              {made.code}
            </p>
            <p className="max-w-[70ch] text-ink [overflow-wrap:anywhere]">{hint}</p>
          </>
        ) : (
          <p className="text-ink">This code has expired. Get a new one.</p>
        )}
      </div>
      {works ? (
        <p className="max-w-[70ch] text-ink/70">
          Works once, for {formatCountdown(made.expires_at, now)}. Keep it to yourself: whoever
          types it first uses it.
        </p>
      ) : null}
    </div>
  );
}

/**
 * One line that makes a link code for a plugin and shows it with where to
 * type it. The code lives only in this component's state.
 *
 * @param props - `label` names what is connected; `make` asks for a code;
 *   `onWatch`, called every few seconds while a code works, answers true
 *   once it was used, which takes the code off the page.
 */
export function LinkCodeRow({
  offer,
  label,
  make,
  onWatch,
}: {
  offer: LinkCodeOffer;
  label: string;
  make: (pluginKey: string) => Promise<LinkCode>;
  onWatch?: () => Promise<boolean>;
}) {
  const [made, setMade] = useState<LinkCode | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const forget = useCallback(() => setMade(null), []);

  async function ask() {
    setBusy(true);
    setError(null);
    try {
      setMade(await make(offer.plugin_key));
    } catch (err) {
      setError(joinErrorMessage(err, "Could not make a code."));
    } finally {
      setBusy(false);
    }
  }

  const action = made ? "Get a new code" : "Get a code";
  return (
    <div className="space-y-3 py-3.5 text-base/5.5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0 flex-1 basis-40">
          <p className="font-semibold text-ink [overflow-wrap:anywhere]">{label}</p>
          <p className="text-ink/70 [overflow-wrap:anywhere]">{offer.plugin_name}</p>
        </div>
        <Button
          type="button"
          variant="secondary"
          disabled={busy}
          aria-label={`${action}: ${label}`}
          onClick={() => void ask()}
        >
          {action}
        </Button>
      </div>
      {error ? (
        <p className="font-semibold text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      {made ? (
        <ShownCode
          key={made.code}
          made={made}
          hint={offer.hint}
          onWatch={onWatch}
          onUsed={forget}
        />
      ) : null}
    </div>
  );
}
