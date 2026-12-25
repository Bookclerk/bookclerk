import {
  useContext,
  useEffect,
  useId,
  useRef,
  useState,
  type InputHTMLAttributes,
  type ReactNode,
  type SelectHTMLAttributes,
} from "react";
import { Check, ChevronDown, ChevronLeft, ChevronRight, Copy } from "lucide-react";
import { FocusedRowContext } from "@/components/settings/focusedRow";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useKeyChanged } from "@/lib/hooks";
import { inAppClick } from "@/lib/links";
import { cn } from "@/lib/utils";

/** The line of a row: its name at the start, its value or control at the end. */
const lineClass = "flex min-h-14 w-full items-center gap-3.5 py-2 text-left text-base/5";

/** The keyboard focus ring of a row. */
const focusClass =
  "rounded-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal";

/** A select, in a row or a form. */
const selectClass =
  "min-h-10 rounded-md border border-ink/15 bg-card-strong px-2.5 text-base text-ink outline-none focus:border-teal focus:ring-2 focus:ring-teal/30 disabled:opacity-60";

/** Where a page inside another leads back to. */
export interface BackTarget {
  /** The outer page's name. */
  label: string;
  /** Its address. */
  href: string;
  /** Opens it in the app. */
  onOpen: () => void;
}

/**
 * The way back to the page this one is inside.
 *
 * @param props - See {@link BackTarget}.
 */
export function BackLink({ label, href, onOpen }: BackTarget) {
  return (
    <a
      href={href}
      onClick={inAppClick(onOpen)}
      className={cn(
        focusClass,
        "-ml-1 inline-flex min-h-10 items-center gap-1 pr-3 text-base font-semibold text-ink hover:text-teal-text",
      )}
    >
      <ChevronLeft className="h-5 w-5" aria-hidden />
      {label}
    </a>
  );
}

/**
 * A Settings page: its name, a line about it, its actions and, for a page
 * inside another, the way back.
 *
 * @param props - `title` is the page's `h1`; `back` leads to the page this
 *   one is inside; `actions` sit at the end of the line.
 */
export function SettingsTitle({
  title,
  back,
  actions,
  children,
}: {
  title: ReactNode;
  back?: BackTarget;
  actions?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <div className="space-y-0.5">
      {back ? <BackLink {...back} /> : null}
      <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-2">
        <h1 className="min-w-0 font-display text-[1.625rem]/8.5 font-bold text-ink [overflow-wrap:anywhere] md:text-[2rem]/10.5">
          {title}
        </h1>
        {actions ? <div className="flex flex-wrap items-center gap-2">{actions}</div> : null}
      </div>
      {children ? <p className="max-w-[70ch] text-ink/70">{children}</p> : null}
    </div>
  );
}

/**
 * A titled card of rows.
 *
 * @param props - `title` names the group (none for a card on its own),
 *   `label` names an untitled one for assistive technology, `sub` explains
 *   it, and `actions` sit beside the title.
 */
export function Group({
  title,
  label,
  sub,
  actions,
  children,
}: {
  title?: string;
  label?: string;
  sub?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
}) {
  const headingId = useId();
  return (
    <section
      className="space-y-2"
      aria-labelledby={title ? headingId : undefined}
      aria-label={title ? undefined : label}
    >
      {title ? (
        <div className="flex flex-wrap items-end justify-between gap-x-4 gap-y-1">
          <h2 id={headingId} className="font-display text-xl font-semibold text-ink">
            {title}
          </h2>
          {actions}
        </div>
      ) : null}
      {sub ? <p className="max-w-[75ch] text-ink/70">{sub}</p> : null}
      <div className="divide-y divide-ink/10 rounded-xl bg-card px-3.5 shadow-sm ring-1 ring-ink/5 md:px-5">
        {children}
      </div>
    </section>
  );
}

/** The name of a row and the line under it. */
function RowLabel({
  label,
  sub,
  subId,
  danger = false,
}: {
  label: ReactNode;
  sub?: ReactNode;
  subId?: string;
  danger?: boolean;
}) {
  return (
    <span className="flex min-w-0 flex-1 flex-col">
      <span className={cn("font-semibold", danger ? "text-brick-text" : "text-ink")}>{label}</span>
      {sub ? (
        <span id={subId} className="max-w-[60ch] text-ink/70">
          {sub}
        </span>
      ) : null}
    </span>
  );
}

/** What {@link Row} shows. */
export interface RowProps {
  /** The setting's name. */
  label: ReactNode;
  /** A line under the name. */
  sub?: ReactNode;
  /** The setting's value, at the end of the line. */
  value?: ReactNode;
  /** A control at the end of the line, for a row that does not open. */
  action?: ReactNode;
  /** Names the row for the search box, which can then open it. */
  id?: string;
  /** Colours the name for something that cannot be undone. */
  danger?: boolean;
  /** Starts open. */
  defaultOpen?: boolean;
  /** What opens under the line; without it the row is one line. */
  children?: ReactNode;
}

/**
 * One setting: its name, its value and, when it has more to it, what opens
 * under the line.
 *
 * @param props - See {@link RowProps}.
 */
export function Row({
  label,
  sub,
  value,
  action,
  id,
  danger,
  defaultOpen = false,
  children,
}: RowProps) {
  const focused = useContext(FocusedRowContext);
  const asked = id !== undefined && focused.row === id;
  const [open, setOpen] = useState(defaultOpen || asked);
  const summary = useRef<HTMLElement>(null);
  // Found again from the search box while the page was already showing.
  const askedAgain = useKeyChanged(asked ? focused.request : 0);
  if (askedAgain && asked) setOpen(true);
  useEffect(() => {
    if (!asked) return;
    summary.current?.scrollIntoView({ block: "center" });
    summary.current?.focus({ preventScroll: true });
  }, [asked, focused.request]);

  const end =
    value !== undefined && value !== null ? (
      <span className="max-w-[46%] text-right text-ink/70 [overflow-wrap:anywhere]">{value}</span>
    ) : null;
  if (children === undefined || children === null) {
    return (
      <div className={cn(lineClass, "flex-wrap")}>
        <RowLabel label={label} sub={sub} danger={danger} />
        {end}
        {action}
      </div>
    );
  }
  return (
    <details open={open} onToggle={(e) => setOpen(e.currentTarget.open)} className="group/row">
      <summary
        ref={summary}
        className={cn(
          lineClass,
          focusClass,
          "cursor-pointer list-none [&::-webkit-details-marker]:hidden",
        )}
      >
        <RowLabel label={label} sub={sub} danger={danger} />
        {end}
        <ChevronDown
          className="h-4.5 w-4.5 shrink-0 text-ink/70 transition-transform group-open/row:rotate-180 motion-reduce:transition-none"
          aria-hidden
        />
      </summary>
      <div className="flex flex-col gap-3.5 pb-5 pt-1">{children}</div>
    </details>
  );
}

/**
 * The switch itself, for a line that has more in it than {@link SwitchRow}.
 *
 * @param props - Names it with `aria-label` or `aria-labelledby`.
 */
export function Switch({
  checked,
  disabled,
  onChange,
  ...named
}: Pick<
  InputHTMLAttributes<HTMLInputElement>,
  "aria-label" | "aria-labelledby" | "aria-describedby" | "title"
> & {
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <input
      type="checkbox"
      role="switch"
      checked={checked}
      disabled={disabled}
      onChange={(e) => onChange(e.target.checked)}
      className="relative h-7 w-11.5 shrink-0 cursor-[inherit] appearance-none rounded-full border-2 border-ink/60 bg-transparent transition-colors after:absolute after:left-0.75 after:top-0.75 after:h-4.5 after:w-4.5 after:rounded-full after:bg-ink/60 after:transition-transform checked:border-teal checked:bg-teal checked:after:translate-x-4.5 checked:after:bg-card focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal disabled:opacity-50 motion-reduce:transition-none motion-reduce:after:transition-none"
      {...named}
    />
  );
}

/**
 * A setting that is on or off, saved as soon as it changes.
 *
 * @param props - `sub` explains it; `disabled` while it saves or may not be
 *   changed.
 */
export function SwitchRow({
  label,
  sub,
  checked,
  disabled,
  onChange,
}: {
  label: string;
  sub?: ReactNode;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  const id = useId();
  return (
    <label className={cn(lineClass, disabled ? "cursor-default" : "cursor-pointer")}>
      <span className="flex min-w-0 flex-1 flex-col">
        <span id={`${id}-name`} className="font-semibold text-ink">
          {label}
        </span>
        {sub ? (
          <span id={`${id}-sub`} className="max-w-[60ch] text-ink/70">
            {sub}
          </span>
        ) : null}
      </span>
      <Switch
        aria-labelledby={`${id}-name`}
        aria-describedby={sub ? `${id}-sub` : undefined}
        checked={checked}
        disabled={disabled}
        onChange={onChange}
      />
    </label>
  );
}

/**
 * A setting with a few choices, saved as soon as one is picked.
 *
 * @param props - `sub` explains it; `children` are the options.
 */
export function PickRow({
  label,
  sub,
  name,
  children,
  ...select
}: Omit<SelectHTMLAttributes<HTMLSelectElement>, "className"> & {
  label: string;
  sub?: ReactNode;
  children: ReactNode;
}) {
  const id = useId();
  return (
    // The choice drops below the name where both do not fit, so neither is
    // cut short.
    <div className={cn(lineClass, "flex-wrap gap-y-1.5")}>
      <label
        htmlFor={id}
        className={cn("flex min-w-0 flex-1 flex-col", sub ? "basis-60" : "basis-32")}
      >
        <span className="font-semibold text-ink">{label}</span>
        {sub ? <span className="max-w-[60ch] text-ink/70">{sub}</span> : null}
      </label>
      <select id={id} name={name} className={cn(selectClass, "max-w-full")} {...select}>
        {children}
      </select>
    </div>
  );
}

/**
 * A row that opens another page.
 *
 * @param props - `href` is the page's address and `onOpen` opens it in the
 *   app; `children` replace the plain name, such as a patron's row.
 */
export function LinkRow({
  href,
  onOpen,
  children,
}: {
  href: string;
  onOpen: () => void;
  children: ReactNode;
}) {
  return (
    <a href={href} onClick={inAppClick(onOpen)} className={cn(lineClass, focusClass)}>
      {children}
      <ChevronRight className="h-4 w-4 shrink-0 text-ink/70" aria-hidden />
    </a>
  );
}

/** Fields side by side where there is room for them. */
export function Fields({ children }: { children: ReactNode }) {
  return (
    <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,14rem),1fr))] items-start gap-x-3.5 gap-y-3">
      {children}
    </div>
  );
}

/**
 * One labelled text field.
 *
 * @param props - The input's own attributes, with its `label`, a `hint`
 *   under it, and `wide` for a field that takes the whole line.
 */
export function Field({
  label,
  hint,
  wide = false,
  className,
  ...input
}: InputHTMLAttributes<HTMLInputElement> & { label: string; hint?: ReactNode; wide?: boolean }) {
  const id = useId();
  return (
    <div className={cn("flex min-w-0 flex-col gap-1", wide && "col-span-full")}>
      <label htmlFor={id} className="text-[0.9375rem]/5 text-ink/70">
        {label}
      </label>
      <Input
        id={id}
        aria-describedby={hint ? `${id}-hint` : undefined}
        className={cn("min-h-10 text-base", className)}
        {...input}
      />
      {hint ? (
        <p id={`${id}-hint`} className="text-sm text-ink/70">
          {hint}
        </p>
      ) : null}
    </div>
  );
}

/**
 * One labelled choice in a form.
 *
 * @param props - The select's own attributes, with its `label` and options.
 */
export function PickField({
  label,
  children,
  ...select
}: Omit<SelectHTMLAttributes<HTMLSelectElement>, "className"> & {
  label: string;
  children: ReactNode;
}) {
  const id = useId();
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <label htmlFor={id} className="text-[0.9375rem]/5 text-ink/70">
        {label}
      </label>
      <select id={id} className={cn(selectClass, "w-full")} {...select}>
        {children}
      </select>
    </div>
  );
}

/**
 * One labelled text of several lines.
 *
 * @param props - The value, its `label`, a `hint`, and `onChange`.
 */
export function TextField({
  label,
  hint,
  value,
  placeholder,
  readOnly,
  onChange,
}: {
  label: string;
  hint?: ReactNode;
  value: string;
  placeholder?: string;
  readOnly?: boolean;
  onChange: (value: string) => void;
}) {
  const id = useId();
  return (
    <div className="col-span-full flex min-w-0 flex-col gap-1">
      <label htmlFor={id} className="text-[0.9375rem]/5 text-ink/70">
        {label}
      </label>
      <textarea
        id={id}
        aria-describedby={hint ? `${id}-hint` : undefined}
        className={cn(
          "min-h-20 w-full rounded-md border border-ink/15 bg-card-strong px-3 py-2 text-base text-ink shadow-sm placeholder:text-ink/70 focus:border-teal focus:outline-none focus:ring-2 focus:ring-teal/30",
          readOnly && "cursor-default bg-ink/5 text-ink/70",
        )}
        value={value}
        placeholder={placeholder}
        readOnly={readOnly}
        onChange={(e) => onChange(e.target.value)}
      />
      {hint ? (
        <p id={`${id}-hint`} className="text-sm text-ink/70">
          {hint}
        </p>
      ) : null}
    </div>
  );
}

/**
 * A tick box in a form that has its own Save.
 *
 * @param props - `sub` explains it.
 */
export function Tick({
  label,
  sub,
  checked,
  disabled,
  onChange,
}: {
  label: string;
  sub?: ReactNode;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <label className="flex items-start gap-2.5 text-base/5.5 text-ink">
      <input
        type="checkbox"
        className="mt-0.5 h-4.5 w-4.5 shrink-0 accent-teal"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
      />
      <span>
        {label}
        {sub ? <span className="block text-ink/70">{sub}</span> : null}
      </span>
    </label>
  );
}

/** The buttons at the end of what a row opens. */
export function Actions({ children }: { children: ReactNode }) {
  return <div className="flex flex-wrap items-center gap-2">{children}</div>;
}

/**
 * Something the page says beside its settings.
 *
 * @param props - `tone` is `warn` for something that needs the reader;
 *   `actions` sit at the end.
 */
export function Note({
  tone = "plain",
  actions,
  children,
}: {
  tone?: "plain" | "warn" | "good";
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div
      className={cn(
        "flex flex-wrap items-center gap-x-4 gap-y-2 rounded-xl px-4.5 py-3.5 text-ink",
        tone === "warn" ? "bg-brick/10" : tone === "good" ? "bg-teal/10" : "bg-ink/5",
      )}
    >
      <div className="min-w-0 flex-1 basis-64">{children}</div>
      {actions ? <div className="flex flex-wrap gap-2">{actions}</div> : null}
    </div>
  );
}

/**
 * What went wrong, and what just happened, on a page.
 *
 * @param props - `error` is announced at once; `notice` politely.
 */
export function PageMessages({ error, notice }: { error?: string | null; notice?: string | null }) {
  return (
    <>
      {error ? (
        <p className="font-semibold text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      {notice ? (
        <p className="font-semibold text-teal-text" role="status">
          {notice}
        </p>
      ) : null}
    </>
  );
}

/**
 * A value to copy, such as an address or a link.
 *
 * @param props - `label` names the value above it and for the button.
 */
export function CopyBox({ label, value }: { label: string; value: string }) {
  const [copied, setCopied] = useState(false);
  const valueChanged = useKeyChanged(value);
  if (valueChanged) setCopied(false);
  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 2200);
    return () => window.clearTimeout(timer);
  }, [copied]);

  async function onCopy() {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
    } catch {
      setCopied(false);
    }
  }

  return (
    <div className="flex flex-col gap-1">
      <p className="text-[0.9375rem]/5 text-ink/70">{label}</p>
      <div className="flex items-center gap-2 rounded-lg bg-ink/5 py-1 pl-3 pr-1">
        <code className="min-w-0 flex-1 font-mono text-[0.9375rem]/5 text-ink [overflow-wrap:anywhere]">
          {value}
        </code>
        <Button
          type="button"
          variant="ghost"
          aria-label={copied ? `Copied ${label}` : `Copy ${label}`}
          onClick={() => void onCopy()}
        >
          {copied ? (
            <Check className="h-4 w-4" aria-hidden />
          ) : (
            <Copy className="h-4 w-4" aria-hidden />
          )}
          {copied ? "Copied" : "Copy"}
        </Button>
        <span className="sr-only" role="status">
          {copied ? `${label} copied` : ""}
        </span>
      </div>
    </div>
  );
}
