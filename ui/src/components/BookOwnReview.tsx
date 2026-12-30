import { useId, useState } from "react";
import { X } from "lucide-react";
import { StarPicker } from "@/components/StarPicker";
import { StarRating } from "@/components/StarRating";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { OwnState } from "@/components/useOwnState";
import type { PatronReviews } from "@/components/useBookRatings";
import { reviewReaders } from "@/lib/bookRatings";
import { utf8Bytes } from "@/lib/ownShelf";

/** Longest review headline the server keeps, in UTF-8 bytes. */
const MAX_TITLE_BYTES = 256;

/** Longest review text the server keeps, in UTF-8 bytes. */
const MAX_TEXT_BYTES = 8192;

/** The ratings a patron gives, with their labels. */
const RATINGS = [
  ["rating_overall", "Overall"],
  ["rating_story", "Story"],
  ["rating_performance", "Narration"],
] as const;

/** Who else reads what the patron writes, and their own choice about it. */
function Readers({ patrons }: { patrons: PatronReviews }) {
  const [saving, setSaving] = useState(false);
  const [failed, setFailed] = useState(false);
  const page = patrons.read;
  if (!page) return null;
  return (
    <div className="text-sm text-ink/70">
      <p>{reviewReaders(page)}</p>
      {page.enabled ? (
        // The library's own switch is not the patron's to turn.
        <button
          type="button"
          disabled={saving}
          className="-mx-1 min-h-10 rounded-sm px-1 font-semibold text-teal-text underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-teal disabled:opacity-50"
          onClick={() => {
            setSaving(true);
            setFailed(false);
            void patrons
              .share(!page.sharing)
              .catch(() => setFailed(true))
              .finally(() => setSaving(false));
          }}
        >
          {page.sharing ? "Don’t share any of my reviews" : "Share my reviews"}
        </button>
      ) : null}
      {failed ? (
        <p role="alert" className="text-brick-text">
          Couldn’t change who reads your reviews. Try again.
        </p>
      ) : null}
    </div>
  );
}

/** The form that rates and reviews, on a copy of what is stored until Save. */
function ReviewForm({
  own,
  store,
  patrons,
  onClose,
}: {
  own: OwnState;
  store: string | null;
  patrons: PatronReviews;
  onClose: () => void;
}) {
  const { stored } = own;
  const [ratings, setRatings] = useState({
    rating_overall: stored.rating_overall,
    rating_story: stored.rating_story,
    rating_performance: stored.rating_performance,
  });
  const [title, setTitle] = useState(stored.review?.title ?? "");
  const [text, setText] = useState(stored.review?.text ?? "");
  const [post, setPost] = useState(stored.review?.post_to_store ?? false);
  const heading = useId();
  // The server's limits count UTF-8 bytes, which `maxLength` does not.
  const limit =
    utf8Bytes(title.trim()) > MAX_TITLE_BYTES
      ? `The headline is too long (at most ${MAX_TITLE_BYTES} bytes).`
      : utf8Bytes(text.trim()) > MAX_TEXT_BYTES
        ? `The review is too long (at most ${MAX_TEXT_BYTES} bytes).`
        : null;
  const headlineAlone = title.trim() !== "" && text.trim() === "";

  /** The review as it would be stored; null for none. */
  const review = () => {
    const body = text.trim();
    if (body === "") return null;
    return { title: title.trim() || null, text: body, post_to_store: post };
  };

  return (
    <form
      aria-labelledby={heading}
      className="space-y-4"
      onSubmit={(e) => {
        e.preventDefault();
        const next = review();
        const was = stored.review ?? null;
        const same =
          next === null
            ? was === null
            : was !== null &&
              next.title === (was.title ?? null) &&
              next.text === was.text &&
              next.post_to_store === (was.post_to_store ?? false);
        void own.save({ ...ratings, ...(same ? {} : { review: next }) }).then((saved) => {
          if (saved) onClose();
        });
      }}
    >
      <div className="flex items-center justify-between gap-3">
        <h3 id={heading} className="font-semibold">
          Your rating and review
        </h3>
        <button
          type="button"
          aria-label="Close without saving"
          onClick={onClose}
          className="-my-1.5 -mr-2 flex h-10 w-10 items-center justify-center rounded-full text-ink/70 hover:bg-ink/5 hover:text-ink focus-visible:outline-2 focus-visible:outline-teal"
        >
          <X className="h-5 w-5" aria-hidden />
        </button>
      </div>
      <div className="grid gap-4 md:grid-cols-[auto_minmax(0,1fr)] md:gap-x-8">
        <div>
          {RATINGS.map(([field, label]) => (
            <div key={field} className="flex items-center gap-2">
              <span className="w-20 text-ink/80">{label}</span>
              <StarPicker
                label={label}
                value={ratings[field]}
                disabled={own.saving}
                onChange={(value) => setRatings((r) => ({ ...r, [field]: value }))}
              />
            </div>
          ))}
        </div>
        <div className="space-y-2.5">
          <Input
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder="Headline (optional)"
            aria-label="Your review headline"
            maxLength={MAX_TITLE_BYTES}
            disabled={own.saving}
          />
          <textarea
            value={text}
            onChange={(e) => setText(e.target.value)}
            placeholder="Your review (optional)"
            aria-label="Your review"
            maxLength={MAX_TEXT_BYTES}
            rows={4}
            disabled={own.saving}
            className="w-full rounded-md border border-ink/15 bg-card-strong px-3 py-2 text-sm text-ink shadow-sm placeholder:text-ink/70 focus:border-teal focus:outline-none focus:ring-2 focus:ring-teal/30 disabled:opacity-50"
          />
          <Readers patrons={patrons} />
        </div>
      </div>
      {limit || headlineAlone ? (
        <p role="alert" className="text-sm text-brick-text">
          {limit ?? "A headline needs a review under it."}
        </p>
      ) : null}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <label className="flex min-h-10 items-center gap-2.5 text-sm">
          <input
            type="checkbox"
            className="h-4 w-4 accent-teal"
            checked={post}
            disabled={own.saving}
            onChange={(e) => setPost(e.target.checked)}
          />
          {store ? `Also post on ${store}` : "Also post on my store account"}
        </label>
        <Button type="submit" disabled={own.saving || limit !== null || headlineAlone}>
          Save
        </Button>
      </div>
    </form>
  );
}

/**
 * The patron's own rating and review of a book: one line that asks until
 * they rate it, then what they gave, with a form behind "Write a review" or
 * "Edit".
 *
 * @param props - The patron's state, and the one store a ticked review is
 *   also posted on, when the book is held on one, and the other patrons'
 *   reviews, whose answer says who reads what is written.
 */
export function BookOwnReview({
  own,
  store,
  patrons,
}: {
  own: OwnState;
  store: string | null;
  patrons: PatronReviews;
}) {
  const [open, setOpen] = useState(false);
  const { stored } = own;
  const given = RATINGS.filter(([field]) => stored[field] != null);
  const review = stored.review ?? null;
  const note = [
    reviewReaders(patrons.read),
    review?.post_to_store ? `Set to be posted on ${store ?? "your store account"} too.` : null,
  ]
    .filter(Boolean)
    .join(" ");
  let body;
  if (open) {
    body = <ReviewForm own={own} store={store} patrons={patrons} onClose={() => setOpen(false)} />;
  } else if (given.length === 0 && !review) {
    body = (
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
        <h3 className="font-semibold">What did you think?</h3>
        <StarPicker
          label="Overall"
          value={null}
          disabled={own.saving}
          onChange={(value) => void own.save({ rating_overall: value })}
        />
        <Button variant="ghost" className="ml-auto text-teal-text" onClick={() => setOpen(true)}>
          Write a review
        </Button>
      </div>
    );
  } else {
    body = (
      <div className="space-y-2">
        <div className="flex flex-wrap items-center gap-x-5 gap-y-1.5">
          <h3 className="font-semibold">Your rating</h3>
          {given.map(([field, label]) => (
            <span key={field} className="inline-flex items-center gap-2">
              <StarRating value={stored[field] ?? 0} starClassName="h-4 w-4" />
              <span className="text-sm text-ink/70">{label}</span>
            </span>
          ))}
          <Button variant="ghost" className="ml-auto text-teal-text" onClick={() => setOpen(true)}>
            {review ? "Edit" : "Edit or write a review"}
          </Button>
        </div>
        {review ? (
          <>
            {review.title ? <p className="font-display font-semibold">{review.title}</p> : null}
            <p className="whitespace-pre-line leading-relaxed">{review.text}</p>
            {note ? <p className="text-sm text-ink/70">{note}</p> : null}
          </>
        ) : null}
      </div>
    );
  }
  return (
    <div className="rounded-xl bg-card-mid px-4 py-3 ring-1 ring-ink/5">
      {body}
      {own.failed ? (
        <p role="alert" className="mt-2 text-sm text-brick-text">
          {own.failed}
        </p>
      ) : null}
    </div>
  );
}
