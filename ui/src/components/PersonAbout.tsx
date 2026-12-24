import { useEffect, useId, useRef, useState } from "react";
import { CoverThumb } from "@/components/CoverThumb";
import { Button } from "@/components/ui/button";
import { ApiError, removeBiography, saveBiography, type PersonAbout } from "@/lib/api";
import { creditParts, initials, type CreditPart } from "@/lib/personAbout";
import { cn } from "@/lib/utils";

/** The look of a quiet text button or link in the credit line. */
const LINK = "font-medium text-teal-text hover:underline";

/** Longest biography the box takes; the server counts bytes and has the last word. */
const MAX_BIOGRAPHY_CHARS = 32_768;

/**
 * An author's or narrator's picture, or their initials when no source has
 * one.
 *
 * @param props - The person's name, the picture's same-origin path, and
 *   `className` to size the frame.
 */
export function PersonPortrait({
  name,
  path,
  className,
}: {
  name: string;
  path?: string;
  className?: string;
}) {
  if (path) return <CoverThumb path={path} size={360} className={className} />;
  return (
    <span
      aria-hidden
      className={cn(
        "flex shrink-0 items-center justify-center rounded-md bg-fold font-display text-3xl font-semibold text-ink/70",
        className,
      )}
    >
      {initials(name)}
    </span>
  );
}

/** One credit: who a biography or picture is from, and under which licence. */
function Credit({ credit }: { credit: CreditPart }) {
  const link = (text: string, url?: string) =>
    url ? (
      <a href={url} target="_blank" rel="noopener noreferrer" className={LINK}>
        {text}
      </a>
    ) : (
      text
    );
  return (
    <span>
      {credit.what} from {link(credit.from, credit.url)}
      {credit.by ? `, by ${credit.by}` : null}
      {credit.licence ? <>, {link(credit.licence, credit.licenceUrl)}</> : null}.
    </span>
  );
}

/** The biography's paragraphs, cut short until the reader asks for the rest. */
function BiographyText({ text }: { text: string }) {
  const [open, setOpen] = useState(false);
  const [cut, setCut] = useState(false);
  const ref = useRef<HTMLParagraphElement>(null);
  const id = useId();
  useEffect(() => {
    const el = ref.current;
    if (!el || open || typeof ResizeObserver === "undefined") return;
    // Measured, as how much fits depends on the width and the text size.
    const observer = new ResizeObserver(() => setCut(el.scrollHeight > el.clientHeight + 1));
    observer.observe(el);
    return () => observer.disconnect();
  }, [open, text]);
  return (
    <>
      <p
        ref={ref}
        id={id}
        className={cn(
          "max-w-[74ch] whitespace-pre-line text-sm text-ink/80",
          open ? null : "line-clamp-6",
        )}
      >
        {text}
      </p>
      {cut || open ? (
        <button
          type="button"
          aria-expanded={open}
          aria-controls={id}
          onClick={() => setOpen(!open)}
          className={cn("self-start text-sm", LINK)}
        >
          {open ? "Show less" : "Read more"}
        </button>
      ) : null}
    </>
  );
}

/** The box an administrator writes this library's biography in. */
function BiographyEditor({
  personId,
  about,
  onClose,
  onSaved,
}: {
  personId: string;
  about: PersonAbout;
  onClose: () => void;
  onSaved: () => Promise<void>;
}) {
  // Only the library's own text is edited: starting from a source's would
  // publish its words without its credit.
  const own = about.biography && !about.biography.source ? about.biography.text : "";
  const [text, setText] = useState(own);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const box = useRef<HTMLTextAreaElement>(null);
  useEffect(() => box.current?.focus(), []);

  /** Sends a change, then shows the page as it is after it. */
  async function send(change: () => Promise<void>) {
    setBusy(true);
    setFailed(null);
    try {
      await change();
      await onSaved();
      onClose();
    } catch (err) {
      setFailed(
        err instanceof ApiError && err.status === 400
          ? `Couldn't save: ${err.message}.`
          : "Couldn't save the biography.",
      );
      setBusy(false);
    }
  }

  return (
    <form
      className="flex max-w-[74ch] flex-col gap-2"
      onSubmit={(e) => {
        e.preventDefault();
        void send(() => saveBiography(personId, text));
      }}
    >
      <textarea
        ref={box}
        value={text}
        onChange={(e) => setText(e.target.value)}
        aria-label="Biography"
        placeholder="Who are they, and what are they known for?"
        maxLength={MAX_BIOGRAPHY_CHARS}
        rows={8}
        disabled={busy}
        className="w-full rounded-md border border-ink/20 bg-card px-3 py-2 text-sm text-ink placeholder:text-ink/70 focus:outline-none focus-visible:ring-2 focus-visible:ring-teal/40 disabled:opacity-50"
      />
      <p className="text-xs text-ink/70">
        Everyone who uses this library sees it, instead of the biography from other sources.
      </p>
      {failed ? (
        <p className="text-sm font-medium text-brick-text" role="alert">
          {failed}
        </p>
      ) : null}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" className="h-8 px-3" disabled={busy || text.trim() === ""}>
          Save
        </Button>
        <Button
          type="button"
          variant="secondary"
          className="h-8 px-3"
          disabled={busy}
          onClick={onClose}
        >
          Cancel
        </Button>
        {own ? (
          <Button
            type="button"
            variant="secondary"
            className="h-8 px-3"
            disabled={busy}
            onClick={() => void send(() => removeBiography(personId))}
          >
            Remove ours
          </Button>
        ) : null}
      </div>
    </form>
  );
}

/**
 * An author's or narrator's picture and biography, with where each came
 * from, and a box to write the biography for those who may.
 *
 * @param props - The person, what is known about them, and `onChanged`,
 *   which reads the page again after a biography is saved or removed.
 */
export function PersonAboutSection({
  personId,
  name,
  about,
  onChanged,
}: {
  personId: string;
  name: string;
  about: PersonAbout;
  onChanged: () => Promise<void>;
}) {
  const [editing, setEditing] = useState(false);
  const { biography, picture } = about;
  const credits = creditParts(about);
  const written = biography !== undefined && biography.source === undefined;
  return (
    <section
      aria-label={`About ${name}`}
      className="flex flex-col gap-4 sm:flex-row sm:items-start"
    >
      <PersonPortrait name={name} path={picture?.image_path} className="h-32 w-32" />
      <div className="flex min-w-0 flex-1 flex-col gap-2">
        {editing ? (
          <BiographyEditor
            personId={personId}
            about={about}
            onClose={() => setEditing(false)}
            onSaved={onChanged}
          />
        ) : (
          <>
            {biography ? (
              <BiographyText key={biography.text} text={biography.text} />
            ) : (
              <p className="text-sm text-ink/70" role={about.filling ? "status" : undefined}>
                {about.filling
                  ? "Looking for a biography and picture…"
                  : `No biography of ${name} yet.`}
              </p>
            )}
            <p className="flex flex-wrap gap-x-3 gap-y-1 text-xs text-ink/70 empty:hidden">
              {written ? <span>Written by a librarian here.</span> : null}
              {credits.map((credit) => (
                <Credit key={credit.what} credit={credit} />
              ))}
              {about.editable ? (
                <button type="button" onClick={() => setEditing(true)} className={LINK}>
                  {written ? "Edit" : biography ? "Write our own" : "Write one"}
                </button>
              ) : null}
            </p>
          </>
        )}
      </div>
    </section>
  );
}
