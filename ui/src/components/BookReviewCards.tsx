import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { StarRating } from "@/components/StarRating";
import { UserAvatar } from "@/components/UserAvatar";
import type { TitleReview } from "@/lib/api";
import type { PatronReview } from "@/lib/bookPage";
import { formatDate } from "@/lib/libraryFilters";
import {
  decodeHtmlEntities,
  parseGuidedReviewBody,
  prepareDescriptionHtml,
  type GuidedReviewSection,
} from "@/lib/safeHtml";
import { userDisplayLabel } from "@/lib/userLabel";
import { cn, proseClass } from "@/lib/utils";

/**
 * Text folded to its first lines, with "Read more" when it is longer.
 *
 * @param props - `clamp` is the line-clamp class of the folded text,
 *   `content` changes when the text does, and `className` styles it.
 */
export function Folded({
  clamp,
  content,
  className,
  children,
}: {
  clamp: string;
  content: string;
  className?: string;
  children: ReactNode;
}) {
  const [expanded, setExpanded] = useState(false);
  const [long, setLong] = useState(false);
  const ref = useRef<HTMLDivElement | null>(null);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || expanded) return;
    // A clamped box often reports its clipped height as its full one, so
    // measure with the clamp off. A turned phone or a resized window folds
    // other lines, so measure again then.
    const measure = () => {
      el.classList.remove(clamp);
      const full = el.scrollHeight;
      el.classList.add(clamp);
      setLong(full > el.clientHeight + 2);
    };
    measure();
    const resized = new ResizeObserver(measure);
    resized.observe(el.parentElement ?? el);
    return () => resized.disconnect();
  }, [content, expanded, clamp]);

  return (
    <div className="space-y-2">
      <div ref={ref} className={cn(className, !expanded && clamp)}>
        {children}
      </div>
      {long || expanded ? (
        <button
          type="button"
          aria-expanded={expanded}
          className="rounded-sm font-semibold text-teal-text hover:underline focus-visible:outline-2 focus-visible:outline-teal"
          onClick={() => setExpanded((v) => !v)}
        >
          {expanded ? "Show less" : "Read more"}
        </button>
      ) : null}
    </div>
  );
}

/** The frame of one review. */
const CARD = "mb-4 break-inside-avoid space-y-2 rounded-xl bg-card p-4 shadow-sm ring-1 ring-ink/5";

/** A guided review: each question over its answer, in a teal panel. */
function Guided({ sections }: { sections: GuidedReviewSection[] }) {
  return sections.map((section, i) => {
    const answer = prepareDescriptionHtml(section.answer);
    const question = section.question || section.type;
    return (
      <div key={`${section.type}-${i}`} className="mb-3 space-y-1 last:mb-0">
        {question ? <p className="font-semibold text-teal-text">{question}</p> : null}
        {answer ? (
          // Safe: prepareDescriptionHtml escapes text and emits only allowlisted tags.
          <div className={proseClass} dangerouslySetInnerHTML={{ __html: answer }} />
        ) : null}
      </div>
    );
  });
}

/**
 * One review from a store: its headline, stars, author, date and store, then
 * its text, or a guided review's questions and answers.
 *
 * @param props - The review, and the store's name.
 */
export function StoreReviewCard({ review, store }: { review: TitleReview; store: string }) {
  const guided = parseGuidedReviewBody(review.body);
  const title = review.title?.trim() ? decodeHtmlEntities(review.title.trim()) : null;
  const author = review.author_name?.trim() ? decodeHtmlEntities(review.author_name.trim()) : null;
  const submitted = review.submitted_at ? formatDate(review.submitted_at) : null;
  return (
    <article className={CARD}>
      {title ? <h4 className="font-display text-lg font-semibold leading-snug">{title}</h4> : null}
      <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1 text-sm text-ink/70">
        {review.overall_rating != null ? (
          <StarRating value={review.overall_rating} starClassName="h-4 w-4" />
        ) : null}
        <span>{[author, submitted].filter(Boolean).join(", ")}</span>
        <span className="ml-auto text-xs">{store}</span>
      </div>
      {guided ? (
        <Folded
          clamp="line-clamp-8"
          content={review.body}
          className="rounded-lg bg-teal/10 px-3.5 py-3 leading-relaxed text-ink/90"
        >
          <Guided sections={guided} />
        </Folded>
      ) : (
        <Folded clamp="line-clamp-5" content={review.body} className="leading-relaxed text-ink/90">
          <div
            className={proseClass}
            // Safe: prepareDescriptionHtml escapes text and emits only allowlisted tags.
            dangerouslySetInnerHTML={{ __html: prepareDescriptionHtml(review.body) }}
          />
        </Folded>
      )}
    </article>
  );
}

/**
 * One review by another patron of the library: who wrote it, their stars,
 * headline and text.
 *
 * @param props - The review.
 */
export function PatronReviewCard({ review }: { review: PatronReview }) {
  const { author } = review;
  const name = author.operator
    ? "Operator"
    : userDisplayLabel({ display_name: author.display_name, login_name: author.login_name });
  const picture = author.picture_path;
  return (
    <article className={CARD}>
      <div className="flex items-center gap-2.5">
        <UserAvatar
          userId={author.user_id ?? undefined}
          label={name}
          hasAvatar={author.has_avatar}
          avatarSource={author.avatar_source}
          gravatarHash={author.gravatar_hash}
          ssoPictures={
            picture
              ? [
                  {
                    identity_id: author.identity_id ?? 0,
                    provider: "sso",
                    picture_url: author.picture_url ?? "",
                    picture_path: picture,
                  },
                ]
              : []
          }
          className="h-9 w-9 text-sm"
        />
        <span className="min-w-0 flex-1 truncate font-semibold">{name}</span>
        <span className="text-sm text-ink/70">{formatDate(review.written_at)}</span>
      </div>
      {review.title ? (
        <h4 className="font-display text-lg font-semibold leading-snug">{review.title}</h4>
      ) : null}
      {review.rating_overall != null ? (
        <StarRating value={review.rating_overall} starClassName="h-4 w-4" />
      ) : null}
      <Folded
        clamp="line-clamp-5"
        content={review.text}
        className="whitespace-pre-line leading-relaxed text-ink/90"
      >
        {review.text}
      </Folded>
    </article>
  );
}
