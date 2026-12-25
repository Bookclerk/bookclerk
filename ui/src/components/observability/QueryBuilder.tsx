import { Plus, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  attributeField,
  attributeKey,
  fieldsOf,
  isNumberField,
  MEASURES,
  newBuilder,
  NUMBER_OPS,
  SIGNALS,
  TEXT_OPS,
  type BuilderState,
  type Filter,
  type FilterOp,
  type MeasureKind,
  type ObservabilitySignal,
} from "@/lib/observability";
import { cn, selectClass } from "@/lib/utils";

/** The value a group-by or filter select keeps for "an attribute". */
const ATTRIBUTE_CHOICE = "attribute:";

/**
 * The field choice behind a select value, asking for an attribute key when
 * the user picks "Attribute".
 *
 * @param props - The table, the field, and what changes it.
 */
function FieldPicker({
  signal,
  value,
  onChange,
  label,
  allowNone,
}: {
  signal: ObservabilitySignal;
  value: string | null;
  onChange: (field: string | null) => void;
  label: string;
  allowNone?: boolean;
}) {
  const key = value === null ? null : attributeKey(value);
  return (
    <span className="inline-flex flex-wrap items-center gap-1.5">
      <select
        aria-label={label}
        className={cn(selectClass, "max-w-full")}
        value={value === null ? "" : key !== null ? ATTRIBUTE_CHOICE : value}
        onChange={(e) => {
          const next = e.target.value;
          onChange(next === "" ? null : next === ATTRIBUTE_CHOICE ? attributeField("") : next);
        }}
      >
        {allowNone ? <option value="">Nothing</option> : null}
        {fieldsOf(signal).map((field) => (
          <option key={field.name} value={field.name}>
            {field.label}
          </option>
        ))}
        <option value={ATTRIBUTE_CHOICE}>Attribute…</option>
      </select>
      {key !== null ? (
        <Input
          aria-label={`${label}: attribute key`}
          className="min-h-10 w-40 text-base"
          placeholder="http.route"
          value={key}
          onChange={(e) => onChange(attributeField(e.target.value))}
        />
      ) : null}
    </span>
  );
}

/** The value the dataset select keeps for "every dataset"; no dataset's name is empty. */
const EVERY_DATASET = "";

/**
 * Which plugin dataset the data points come from. The one picked stays
 * offered when the range read holds none of its points.
 *
 * @param props - The dataset picked, the ones the store holds, and what
 *   changes the choice.
 */
function DatasetPicker({
  value,
  datasets,
  onChange,
}: {
  value: string | null;
  datasets: string[];
  onChange: (dataset: string | null) => void;
}) {
  const offered = value === null || datasets.includes(value) ? datasets : [value, ...datasets];
  return (
    <span className="inline-flex max-w-full flex-wrap items-center gap-2">
      <span>of</span>
      <select
        aria-label="Dataset"
        className={cn(selectClass, "max-w-full")}
        value={value ?? EVERY_DATASET}
        onChange={(e) => onChange(e.target.value === EVERY_DATASET ? null : e.target.value)}
      >
        <option value={EVERY_DATASET}>Every dataset</option>
        {offered.map((dataset) => (
          <option key={dataset} value={dataset}>
            {dataset}
          </option>
        ))}
      </select>
    </span>
  );
}

/**
 * The Query Builder: a table, filters, a measure and what splits it.
 *
 * @param props - The builder, the datasets to pick from, and what changes it.
 */
export function QueryBuilder({
  state,
  datasets,
  onChange,
}: {
  state: BuilderState;
  datasets: string[];
  onChange: (state: BuilderState) => void;
}) {
  const numbers = fieldsOf(state.signal).filter((f) => f.type === "number");
  const setFilter = (i: number, filter: Filter) =>
    onChange({ ...state, filters: state.filters.map((f, j) => (j === i ? filter : f)) });
  return (
    <div className="space-y-3 text-ink">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        <span className="inline-flex max-w-full flex-wrap items-center gap-2">
          <label htmlFor="observability-signal">Show</label>
          <select
            id="observability-signal"
            className={cn(selectClass, "max-w-full")}
            value={state.signal}
            onChange={(e) => onChange(newBuilder(e.target.value as ObservabilitySignal))}
          >
            {SIGNALS.map((signal) => (
              <option key={signal.id} value={signal.id}>
                {signal.label}
              </option>
            ))}
          </select>
        </span>
        {state.signal === "data_points" ? (
          <DatasetPicker
            value={state.dataset}
            datasets={datasets}
            onChange={(dataset) => onChange({ ...state, dataset })}
          />
        ) : null}
        <span className="inline-flex max-w-full flex-wrap items-center gap-2">
          <span>measured as</span>
          <select
            aria-label="Measure"
            className={cn(selectClass, "max-w-full")}
            value={state.measure}
            onChange={(e) => onChange({ ...state, measure: e.target.value as MeasureKind })}
          >
            {MEASURES.filter((m) => m.id === "count" || numbers.length).map((m) => (
              <option key={m.id} value={m.id}>
                {m.label}
              </option>
            ))}
          </select>
          {state.measure !== "count" ? (
            <select
              aria-label="Measured field"
              className={cn(selectClass, "max-w-full")}
              value={state.measureField}
              onChange={(e) => onChange({ ...state, measureField: e.target.value })}
            >
              {numbers.map((field) => (
                <option key={field.name} value={field.name}>
                  {field.label}
                </option>
              ))}
            </select>
          ) : null}
        </span>
        <span className="inline-flex max-w-full flex-wrap items-center gap-2">
          <span>split by</span>
          <FieldPicker
            signal={state.signal}
            label="Split by"
            allowNone
            value={state.groupBy}
            onChange={(groupBy) => onChange({ ...state, groupBy })}
          />
        </span>
      </div>
      {state.filters.map((filter, i) => {
        const ops = isNumberField(state.signal, filter.field) ? NUMBER_OPS : TEXT_OPS;
        return (
          <div key={i} className="flex flex-wrap items-center gap-2">
            <span className="w-11">{i === 0 ? "where" : "and"}</span>
            <FieldPicker
              signal={state.signal}
              label={`Filter ${i + 1} field`}
              value={filter.field}
              onChange={(field) => {
                const next = field ?? "level";
                const nextOps = isNumberField(state.signal, next) ? NUMBER_OPS : TEXT_OPS;
                setFilter(i, {
                  ...filter,
                  field: next,
                  op: nextOps.includes(filter.op) ? filter.op : "is",
                });
              }}
            />
            <select
              aria-label={`Filter ${i + 1} comparison`}
              className={cn(selectClass, "max-w-full")}
              value={filter.op}
              onChange={(e) => setFilter(i, { ...filter, op: e.target.value as FilterOp })}
            >
              {ops.map((op) => (
                <option key={op} value={op}>
                  {op}
                </option>
              ))}
            </select>
            <Input
              aria-label={`Filter ${i + 1} value`}
              className="min-h-10 w-48 min-w-0 flex-1 text-base sm:max-w-64"
              inputMode={isNumberField(state.signal, filter.field) ? "decimal" : undefined}
              placeholder={filter.field === "duration_ns" ? "milliseconds" : "value"}
              value={filter.value}
              onChange={(e) => setFilter(i, { ...filter, value: e.target.value })}
            />
            <Button
              type="button"
              variant="ghost"
              className="min-h-10 min-w-10 px-2"
              aria-label={`Remove filter ${i + 1}`}
              onClick={() =>
                onChange({ ...state, filters: state.filters.filter((_, j) => j !== i) })
              }
            >
              <X aria-hidden="true" className="h-4 w-4" />
            </Button>
          </div>
        );
      })}
      <Button
        type="button"
        variant="ghost"
        className="-ml-2 min-h-10 px-2 text-base"
        onClick={() =>
          onChange({
            ...state,
            filters: [
              ...state.filters,
              { field: fieldsOf(state.signal)[0]?.name ?? "service", op: "is", value: "" },
            ],
          })
        }
      >
        <Plus aria-hidden="true" className="h-4 w-4" />
        Add a filter
      </Button>
    </div>
  );
}
