import { useId, useState, type ReactNode } from "react";
import { TASTE_CHARTS, type MyTaste, type TasteChart as ChartKind } from "@/lib/api";
import {
  arcPath,
  type Arc,
  bubbles,
  CHART_LABEL,
  chartGroups,
  sunburst,
  treemap,
} from "@/lib/tasteChart";
import { cn } from "@/lib/utils";

/** The chart's side, in SVG units. */
const SIZE = 400;

/** The colours groups take in turn, as theme variables. */
const GROUP_COLOURS = ["--color-teal", "--color-ink-soft", "--color-brick", "--color-ink"] as const;

/**
 * A name set at the middle of a ring segment, when the segment has room
 * for some of it.
 *
 * @param arc - The segment.
 * @param name - What to write.
 * @param bold - Whether to set it bold (a group's name).
 * @returns The label, or nothing when there is no room.
 */
function arcLabel(arc: Arc, name: string, bold = false): ReactNode {
  const middle = (arc.inner + arc.outer) / 2;
  const angle = (arc.start + arc.end) / 2;
  const room = Math.min(middle * (arc.end - arc.start), (arc.outer - arc.inner) * 1.5);
  const text = fit(name, room - 6, bold ? 6.2 : 5.6);
  if (!text || arc.end - arc.start < 0.18) return null;
  return (
    <text
      x={SIZE / 2 + middle * Math.sin(angle)}
      y={SIZE / 2 - middle * Math.cos(angle) + 3}
      textAnchor="middle"
      className={cn(
        "pointer-events-none fill-ink",
        bold ? "text-[11px] font-semibold" : "text-[10px]",
      )}
    >
      {text}
    </text>
  );
}

/** A theme colour mixed to `share` percent over the page. */
function tint(colour: string, share: number): string {
  return `color-mix(in srgb, var(${colour}) ${share}%, transparent)`;
}

/** Props of {@link TasteChart}. */
export interface TasteChartProps {
  /** The viewer's taste, ready. */
  taste: MyTaste;
  /** The chart to draw. */
  chart: ChartKind;
  /** Saves another chart as the viewer's choice. */
  onChart: (chart: ChartKind) => void;
  /** True while a choice is being saved. */
  busy?: boolean;
}

/**
 * The viewer's taste as one picture: the broad groups and the interests in
 * each, sized by their books, as a treemap, a sunburst or packed bubbles,
 * with a switcher between the three. Choosing an interest names it and its
 * group below the chart.
 */
export function TasteChart({ taste, chart, onChart, busy = false }: TasteChartProps) {
  const groups = chartGroups(taste);
  const [focus, setFocus] = useState<{ group: string; leaf?: string } | null>(null);
  const labelId = useId();
  const named = focus
    ? (() => {
        const group = groups.find((g) => g.id === focus.group);
        const leaf = group?.leaves.find((l) => l.id === focus.leaf);
        if (!group) return null;
        if (!leaf || group.leaves.length === 1) return leaf?.name ?? group.name;
        return `${leaf.name}, in ${group.name}`;
      })()
    : null;

  /** A focusable shape that names what it stands for. */
  const item = (
    key: string,
    name: string,
    target: { group: string; leaf?: string },
    shape: ReactNode,
  ) => (
    <g
      key={key}
      tabIndex={0}
      role="img"
      aria-label={name}
      className="cursor-default focus:outline-none [&:focus-visible>*:first-child]:stroke-ink"
      onMouseEnter={() => setFocus(target)}
      onMouseLeave={() => setFocus(null)}
      onFocus={() => setFocus(target)}
      onBlur={() => setFocus(null)}
    >
      {shape}
      <title>{name}</title>
    </g>
  );

  const picture = (() => {
    switch (chart) {
      case "treemap":
        return treemap(groups, SIZE).map(({ group, shape, leaves }, i) => {
          const colour = GROUP_COLOURS[i % GROUP_COLOURS.length] ?? "--color-teal";
          return (
            <g key={group.id}>
              <rect
                x={shape.x}
                y={shape.y}
                width={shape.w}
                height={shape.h}
                rx={4}
                style={{ fill: tint(colour, 14) }}
              />
              {shape.h > 54 && shape.w > 60 ? (
                <text
                  x={shape.x + 6}
                  y={shape.y + 13}
                  className="pointer-events-none fill-ink text-[11px] font-semibold"
                >
                  {fit(group.name, shape.w - 12, 6.2)}
                </text>
              ) : null}
              {leaves.map((leaf, k) => {
                const what = group.leaves[k];
                if (!what) return null;
                return item(
                  what.id,
                  what.name,
                  { group: group.id, leaf: what.id },
                  <>
                    <rect
                      x={leaf.x}
                      y={leaf.y}
                      width={leaf.w}
                      height={leaf.h}
                      rx={3}
                      strokeWidth={2}
                      style={{ fill: tint(colour, focus?.leaf === what.id ? 60 : 38) }}
                      className="stroke-transparent"
                    />
                    {leaf.w > 46 && leaf.h > 20 ? (
                      <text
                        x={leaf.x + 5}
                        y={leaf.y + 14}
                        className="pointer-events-none fill-ink text-[10px]"
                      >
                        {fit(what.name, leaf.w - 10, 5.6)}
                      </text>
                    ) : null}
                  </>,
                );
              })}
            </g>
          );
        });
      case "sunburst":
        return sunburst(groups, SIZE).map(({ group, shape, leaves }, i) => {
          const colour = GROUP_COLOURS[i % GROUP_COLOURS.length] ?? "--color-teal";
          return (
            <g key={group.id}>
              {item(
                `${group.id}-ring`,
                group.name,
                { group: group.id },
                <>
                  <path
                    d={arcPath(shape, SIZE / 2, SIZE / 2)}
                    strokeWidth={2}
                    className="stroke-paper"
                    style={{
                      fill: tint(colour, focus?.group === group.id && !focus.leaf ? 70 : 50),
                    }}
                  />
                  {arcLabel(shape, group.name, true)}
                </>,
              )}
              {leaves.map((leaf, k) => {
                const what = group.leaves[k];
                if (!what) return null;
                return item(
                  what.id,
                  what.name,
                  { group: group.id, leaf: what.id },
                  <>
                    <path
                      d={arcPath(leaf, SIZE / 2, SIZE / 2)}
                      strokeWidth={2}
                      className="stroke-paper"
                      style={{ fill: tint(colour, focus?.leaf === what.id ? 55 : 28) }}
                    />
                    {arcLabel(leaf, what.name)}
                  </>,
                );
              })}
            </g>
          );
        });
      case "bubbles":
        return bubbles(groups, SIZE).map(({ group, shape, leaves }, i) => {
          const colour = GROUP_COLOURS[i % GROUP_COLOURS.length] ?? "--color-teal";
          return (
            <g key={group.id}>
              <circle cx={shape.x} cy={shape.y} r={shape.r} style={{ fill: tint(colour, 12) }} />
              {leaves.map((leaf, k) => {
                const what = group.leaves[k];
                if (!what) return null;
                return item(
                  what.id,
                  what.name,
                  { group: group.id, leaf: what.id },
                  <>
                    <circle
                      cx={leaf.x}
                      cy={leaf.y}
                      r={leaf.r}
                      strokeWidth={2}
                      className="stroke-transparent"
                      style={{ fill: tint(colour, focus?.leaf === what.id ? 62 : 40) }}
                    />
                    {leaf.r > 24 ? (
                      <text
                        x={leaf.x}
                        y={leaf.y + 3}
                        textAnchor="middle"
                        className="pointer-events-none fill-ink text-[10px]"
                      >
                        {fit(what.name, leaf.r * 1.7, 5.6)}
                      </text>
                    ) : null}
                  </>,
                );
              })}
            </g>
          );
        });
    }
  })();

  return (
    <figure className="space-y-2" aria-labelledby={labelId}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <figcaption id={labelId} className="text-sm text-ink/70">
          Your interests in their groups, sized by their books.
        </figcaption>
        <div className="inline-flex rounded-md bg-ink/5 p-0.5" role="radiogroup" aria-label="Chart">
          {TASTE_CHARTS.map((option) => (
            <button
              key={option}
              type="button"
              role="radio"
              aria-checked={chart === option}
              disabled={busy}
              onClick={() => {
                if (chart !== option) onChart(option);
              }}
              className={cn(
                "rounded-sm px-3 py-1 text-sm transition-colors",
                chart === option
                  ? "bg-card font-semibold text-ink shadow-sm"
                  : "text-ink/70 hover:text-ink",
              )}
            >
              {CHART_LABEL[option]}
            </button>
          ))}
        </div>
      </div>
      <svg
        viewBox={`0 0 ${SIZE} ${SIZE}`}
        className="mx-auto h-auto w-full max-w-[clamp(16rem,70vh,42rem)]"
        role="group"
        aria-label={`Your taste as a ${CHART_LABEL[chart].toLowerCase()}`}
      >
        {picture}
      </svg>
      <p className="min-h-5 text-center text-sm text-ink" aria-live="polite">
        {named ?? ""}
      </p>
    </figure>
  );
}

/**
 * `text` cut to fit `width` units at about `perChar` units a character,
 * with an ellipsis when cut.
 */
function fit(text: string, width: number, perChar: number): string {
  const most = Math.floor(width / perChar);
  if (most <= 1) return "";
  return text.length <= most ? text : `${text.slice(0, Math.max(most - 1, 1))}…`;
}
