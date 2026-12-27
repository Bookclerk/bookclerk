import { useCallback, useState, type FormEvent } from "react";
import { Actions, Field, Fields, Group, PickRow, Row } from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import {
  deletePluginPlacement,
  listConfigNodes,
  putPluginPlacement,
  type PluginSettingsGroup,
} from "@/lib/api";
import { useKeyChanged, useLoad } from "@/lib/hooks";
import { parseConstraints, parseReplicas } from "@/lib/placement";

/** What {@link PlacementPanel} needs. */
interface PlacementPanelProps {
  /** The instance to place. */
  plugin: PluginSettingsGroup;
  /** While something is being saved. */
  busy: boolean;
  /** Makes a change, shows a failure on the page, and reads the settings again. */
  run: (action: () => Promise<unknown>, failure: string) => Promise<boolean>;
}

/**
 * The names of the branches a plugin runs on. A branch whose name is not
 * known, or not readable here, goes by its id.
 */
function useBranchNames(ids: readonly string[]): string[] {
  const [names, setNames] = useState<ReadonlyMap<string, string>>(new Map());
  const load = useCallback(async () => {
    try {
      const { nodes } = await listConfigNodes();
      setNames(new Map(nodes.map((node) => [node.node_id, node.runtime.label || node.node_id])));
    } catch {
      // The ids still say where it runs.
    }
  }, []);
  useLoad(load);
  return ids.map((id) => names.get(id) ?? id);
}

/**
 * Where a plugin instance runs: on each branch where someone turned it on, or
 * on as many branches as asked for, which Bookclerk picks among the live ones
 * with the most room that carry every label.
 *
 * @param props - See {@link PlacementPanelProps}.
 */
export function PlacementPanel({ plugin, busy, run }: PlacementPanelProps) {
  const { placement } = plugin;
  const instanceId = plugin.plugin_instance_id;
  const storedReplicas = String(placement?.replicas ?? 1);
  const storedLabels = (placement?.constraints ?? []).join(", ");
  const [placing, setPlacing] = useState(false);
  const [replicas, setReplicas] = useState(storedReplicas);
  const [labels, setLabels] = useState(storedLabels);
  const runningOn = useBranchNames(plugin.present_on ?? []);

  // A new placement (saved here or elsewhere) shows what was stored.
  const storedChanged = useKeyChanged(`${placement?.revision}|${storedReplicas}|${storedLabels}`);
  if (storedChanged) {
    setReplicas(storedReplicas);
    setLabels(storedLabels);
    setPlacing(false);
  }
  if (!instanceId) return null;

  const count = parseReplicas(replicas);
  const byLibrary = Boolean(placement) || placing;
  const now = runningOn.length > 0 ? `Now on ${runningOn.join(", ")}` : "Running nowhere now";

  function onSubmit(event: FormEvent) {
    event.preventDefault();
    if (count === null || !instanceId) return;
    void run(
      () =>
        putPluginPlacement(instanceId, {
          replicas: count,
          constraints: parseConstraints(labels),
          expected_revision: placement?.revision ?? 0,
        }),
      "Where it runs could not be saved.",
    );
  }

  return (
    <Group title="Where it runs">
      <PickRow
        label="Chosen by"
        sub={byLibrary ? undefined : now}
        value={byLibrary ? "library" : "hand"}
        disabled={busy}
        onChange={(e) => {
          if (e.target.value === "library") {
            setPlacing(true);
          } else {
            setPlacing(false);
            if (placement) {
              void run(
                () => deletePluginPlacement(instanceId),
                "Where it runs could not be changed.",
              );
            }
          }
        }}
      >
        <option value="hand">Me, on each branch</option>
        <option value="library">Bookclerk, on the branches with the most room</option>
      </PickRow>
      {byLibrary ? (
        <Row
          key={placement ? "placed" : "new"}
          label="Branches"
          sub={placement ? now : "Not saved yet"}
          value={
            placement
              ? [
                  placement.replicas === "all" ? "All" : String(placement.replicas),
                  ...(placement.constraints.length > 0
                    ? [`labelled ${placement.constraints.join(", ")}`]
                    : []),
                ].join(", ")
              : undefined
          }
          defaultOpen={!placement}
        >
          <form className="flex flex-col gap-3.5" noValidate onSubmit={onSubmit}>
            <fieldset disabled={busy} className="contents">
              <Fields>
                <Field
                  label="How many"
                  hint="A number, or all. 0 stops it everywhere."
                  value={replicas}
                  autoComplete="off"
                  aria-invalid={count === null || undefined}
                  onChange={(e) => setReplicas(e.target.value)}
                />
                <Field
                  label="Only branches labelled"
                  hint="Such as nas, zone=eu or !slow. Give a branch its labels under Branches."
                  value={labels}
                  autoComplete="off"
                  spellCheck={false}
                  onChange={(e) => setLabels(e.target.value)}
                />
              </Fields>
              {count === null ? (
                <p className="font-semibold text-brick-text" role="alert">
                  Enter a whole number of branches, or all.
                </p>
              ) : null}
              <Actions>
                <Button
                  type="submit"
                  variant="secondary"
                  disabled={
                    count === null ||
                    (Boolean(placement) && replicas === storedReplicas && labels === storedLabels)
                  }
                >
                  Save
                </Button>
              </Actions>
            </fieldset>
          </form>
        </Row>
      ) : null}
    </Group>
  );
}
