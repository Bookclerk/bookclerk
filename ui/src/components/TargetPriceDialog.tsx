import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { TargetPrice, Wish } from "@/lib/api";
import { formatMoney } from "@/lib/entityText";
import { amountText, readAmount, wishCurrency } from "@/lib/wishlist";

/**
 * Asks what a wished book may cost before its reader is told.
 *
 * @param props - The wish; `onSave` takes the price, or `null` to wait for
 *   none, and says what went wrong; `onClose` puts the dialog away.
 */
export function TargetPriceDialog({
  wish,
  onSave,
  onClose,
}: {
  wish: Wish;
  onSave: (target: TargetPrice | null) => Promise<string | null>;
  onClose: () => void;
}) {
  const ids = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const currency = wishCurrency(wish);
  const kept = wish.target_price ?? null;
  const [amount, setAmount] = useState(kept ? amountText(kept.price_cents, currency) : "");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function save(target: TargetPrice | null) {
    setBusy(true);
    const failed = await onSave(target);
    // Put away meanwhile: closing now would close another wish's dialog.
    if (dialog.current === null) return;
    setBusy(false);
    if (failed === null) onClose();
    else setError(failed);
  }

  function onSubmit(event: FormEvent) {
    event.preventDefault();
    const cents = readAmount(amount, currency);
    if (cents === null) setError("Enter a price, such as 5 or 4.99.");
    else void save({ price_cents: cents, currency });
  }

  return (
    <dialog
      ref={dialog}
      aria-labelledby={`${ids}-title`}
      onClose={onClose}
      onClick={(event) => {
        // Outside the content is the backdrop, which is the dialog itself.
        if (event.target === event.currentTarget) onClose();
      }}
      className="m-auto w-[min(24rem,calc(100vw-2rem))] max-w-none rounded-xl border border-ink/10 bg-paper p-0 text-ink shadow-xl backdrop:bg-scrim"
    >
      <form className="space-y-4 p-5 sm:p-6" onSubmit={onSubmit} noValidate>
        <div className="space-y-1">
          <h2 id={`${ids}-title`} className="font-display text-xl font-semibold">
            Tell me at a price
          </h2>
          <p className="text-sm text-ink/70">
            You are told of every sale of “{wish.title}”. Set a price to be told as soon as a store
            asks no more than that, sale or not.
          </p>
        </div>
        <div className="space-y-1">
          <label htmlFor={`${ids}-amount`} className="text-sm font-semibold">
            Price in {currency}
          </label>
          <Input
            id={`${ids}-amount`}
            inputMode="decimal"
            autoComplete="off"
            // The amount is why the dialog was opened.
            autoFocus
            value={amount}
            aria-invalid={error !== null}
            aria-describedby={error === null ? undefined : `${ids}-error`}
            onChange={(event) => {
              setAmount(event.target.value);
              setError(null);
            }}
          />
          {error === null ? null : (
            <p id={`${ids}-error`} className="text-sm font-medium text-brick-text" role="alert">
              {error}
            </p>
          )}
        </div>
        <div className="flex flex-wrap justify-end gap-2">
          {kept ? (
            <Button
              type="button"
              variant="ghost"
              className="mr-auto"
              disabled={busy}
              onClick={() => void save(null)}
            >
              Forget {formatMoney(kept.price_cents, kept.currency)}
            </Button>
          ) : null}
          <Button type="button" variant="secondary" disabled={busy} onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit" disabled={busy}>
            Save
          </Button>
        </div>
      </form>
    </dialog>
  );
}
