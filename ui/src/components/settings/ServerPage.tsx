import { useId, useState, type FormEvent } from "react";
import { CpuCoresSlider } from "@/components/CpuCoresSlider";
import { RecoveryCopyReminder } from "@/components/RecoveryCopy";
import { Actions, Field, Group, PickRow, Row, SwitchRow } from "@/components/settings/rows";
import { ServerPageFrame } from "@/components/settings/ServerPageFrame";
import { TextRow } from "@/components/settings/TextRow";
import type { ServerSettings } from "@/components/settings/useServerSettings";
import { Button } from "@/components/ui/button";
import { useKeyChanged, useStoredDraft } from "@/lib/hooks";
import {
  addressesForReach,
  DEFAULT_PORT,
  formatListenAddresses,
  joinListenAddress,
  listenProblem,
  listenReach,
  parseListenAddresses,
  portProblem,
  type ListenAddress,
} from "@/lib/listenAddress";
import { wholeNumberProblem } from "@/lib/serverSettings";

/** How firmly the system must hold plugins and audio work apart. */
const ISOLATION: readonly (readonly [string, string])[] = [
  ["required", "Always"],
  ["best-effort", "When possible"],
  ["off", "Never"],
];

/** Asked before the server answers somewhere else, which happens at once. */
const REACH_QUESTIONS = {
  computer:
    "Answer on this computer only? Every other device loses the connection at once, this one too if it is not the server, and only the server itself can open it up again.",
  network: "Answer every device on the network? Anyone on it can then reach the sign-in page.",
} as const;

/** The server's own limit on a plugin's processor use, in cores. */
const DEFAULT_CORES = 0.8;

/** The server's own `plugins.jail.extra_processes`. */
const DEFAULT_PROCESSES = "2";

/** The highest `plugins.jail.extra_processes` the server accepts. */
const MAX_PROCESSES = 62;

/**
 * The exact addresses the server answers at, for one that is neither this
 * computer's nor everyone's.
 *
 * @param props - The stored addresses.
 */
function AddressesRow({
  stored,
  disabled,
  onSave,
}: {
  stored: string;
  disabled: boolean;
  onSave: (addresses: string) => void;
}) {
  const [draft, setDraft] = useState<ListenAddress[] | null>(null);
  // What was just saved, or changed elsewhere, replaces the edit.
  const storedChanged = useKeyChanged(stored);
  if (storedChanged) setDraft(null);
  const problemId = useId();
  const saved = parseListenAddresses(stored);
  const addresses = draft ?? saved;
  const changed = formatListenAddresses(addresses) !== formatListenAddresses(saved);
  const problem = draft ? listenProblem(draft) : null;

  function edit(index: number, change: Partial<ListenAddress>) {
    setDraft(addresses.map((address, at) => (at === index ? { ...address, ...change } : address)));
  }

  function onSubmit(event: FormEvent) {
    event.preventDefault();
    if (changed && problem === null) onSave(formatListenAddresses(addresses));
  }

  return (
    <Row
      label="Exact addresses"
      value={saved.map(joinListenAddress).join(", ")}
      id="listen-addresses"
    >
      <form className="flex flex-col gap-3.5" noValidate onSubmit={onSubmit}>
        <fieldset disabled={disabled} className="contents">
          {addresses.map((address, index) => (
            <div key={index} className="flex flex-wrap items-end gap-x-3.5 gap-y-2">
              <div className="min-w-0 flex-1 basis-40">
                <Field
                  label={`Address ${index + 1}`}
                  placeholder="127.0.0.1"
                  autoComplete="off"
                  spellCheck={false}
                  value={address.host}
                  onChange={(e) => edit(index, { host: e.target.value })}
                />
              </div>
              <div className="w-28">
                <Field
                  label={`Port ${index + 1}`}
                  inputMode="numeric"
                  placeholder={DEFAULT_PORT}
                  autoComplete="off"
                  value={address.port}
                  onChange={(e) => edit(index, { port: e.target.value })}
                />
              </div>
              <Button
                type="button"
                variant="ghost"
                aria-label={`Remove address ${index + 1}`}
                disabled={addresses.length < 2}
                onClick={() => setDraft(addresses.filter((_, at) => at !== index))}
              >
                Remove
              </Button>
            </div>
          ))}
          {problem ? (
            <p id={problemId} className="font-semibold text-brick-text" role="alert">
              {problem}
            </p>
          ) : null}
          <Actions>
            <Button
              type="button"
              variant="secondary"
              onClick={() =>
                setDraft([...addresses, { host: "", port: addresses[0]?.port || DEFAULT_PORT }])
              }
            >
              Add an address
            </Button>
            <Button
              type="submit"
              variant="secondary"
              disabled={!changed || problem !== null}
              aria-describedby={problem ? problemId : undefined}
            >
              Save
            </Button>
          </Actions>
        </fieldset>
      </form>
    </Row>
  );
}

/**
 * How much of the processor each plugin may use.
 *
 * @param props - The stored limit and this computer's, in cores.
 */
function ProcessorRow({
  stored,
  most,
  disabled,
  onSave,
}: {
  stored: number;
  most: number;
  disabled: boolean;
  onSave: (cores: number) => void;
}) {
  const [cores, setCores] = useStoredDraft(stored);
  return (
    <Row label="Processor" value={`${stored.toFixed(2)} cores`} id="plugin-processor">
      <p className="max-w-[70ch] text-ink/70">
        The most one plugin may use at once; 1.00 is one core. A plugin with nothing to do uses
        none.
      </p>
      <CpuCoresSlider value={cores} onChange={setCores} hostMaxCores={most} disabled={disabled} />
      <Actions>
        <Button
          type="button"
          variant="secondary"
          disabled={disabled || cores === stored}
          onClick={() => onSave(cores)}
        >
          Save
        </Button>
        <Button
          type="button"
          variant="ghost"
          disabled={disabled || cores === DEFAULT_CORES}
          onClick={() => setCores(DEFAULT_CORES)}
        >
          Back to {DEFAULT_CORES.toFixed(2)}
        </Button>
      </Actions>
    </Row>
  );
}

/**
 * Settings, Address and safety: where the server answers, who may change it,
 * and what holds plugins in.
 *
 * @param props - The server's settings.
 */
export function ServerPage({ server }: { server: ServerSettings }) {
  return (
    <ServerPageFrame
      title="Address and safety"
      sub="Where this server answers, and what holds plugins in."
      server={server}
    >
      {({ settings, host_cpu_cores_max, jail_cpu_cores }) => {
        const listen = settings["daemon.listen"] ?? "";
        const addresses = parseListenAddresses(listen);
        const reach = listenReach(addresses);
        const port = addresses[0]?.port ?? DEFAULT_PORT;
        const memory = settings["plugins.jail.memory_mib"] ?? "";
        const processes = settings["plugins.jail.extra_processes"] || DEFAULT_PROCESSES;
        const signIn = settings["daemon.auth.enabled"] === "true";
        const saveListen = (next: string) =>
          server.save({ "daemon.listen": next }, "Saved. Bookclerk answers there now.");
        const isolation = (key: string, label: string, sub: string) => (
          <PickRow
            label={label}
            sub={sub}
            value={settings[key] ?? "required"}
            disabled={server.busy}
            onChange={(e) => void server.save({ [key]: e.target.value })}
          >
            {ISOLATION.map(([value, name]) => (
              <option key={value} value={value}>
                {name}
              </option>
            ))}
          </PickRow>
        );
        return (
          <>
            <RecoveryCopyReminder canSave />
            <Group
              title="Address"
              sub="A new address works as soon as it is saved, without a restart."
            >
              <PickRow
                label="Who can open it"
                value={reach}
                disabled={server.busy}
                onChange={(e) => {
                  const next = e.target.value;
                  if (next !== "computer" && next !== "network") return;
                  if (!window.confirm(REACH_QUESTIONS[next])) return;
                  void saveListen(formatListenAddresses(addressesForReach(next, port)));
                }}
              >
                <option value="computer">This computer only</option>
                <option value="network">Every device on the network</option>
                {reach === "custom" ? <option value="custom">The addresses below</option> : null}
              </PickRow>
              {reach === "custom" ? null : (
                <TextRow
                  label="Port"
                  shown={port}
                  id="port"
                  field="Port"
                  hint={`Usually ${DEFAULT_PORT}. The tray icon opens it on this computer.`}
                  stored={port}
                  disabled={server.busy}
                  check={portProblem}
                  onSave={(next) =>
                    void saveListen(formatListenAddresses(addressesForReach(reach, next.trim())))
                  }
                />
              )}
              <AddressesRow
                stored={listen}
                disabled={server.busy}
                onSave={(next) => void saveListen(next)}
              />
            </Group>
            <Group title="Safety">
              <SwitchRow
                label="Ask for operator sign-in"
                sub="Off, anyone who can open this address can change every setting"
                checked={signIn}
                disabled={server.busy}
                onChange={(on) => {
                  if (
                    !on &&
                    !window.confirm(
                      "Stop asking for operator sign-in? Anyone who can open this address can then change every setting.",
                    )
                  ) {
                    return;
                  }
                  void server.save({ "daemon.auth.enabled": String(on) });
                }}
              />
              {isolation(
                "plugins.isolation",
                "Keep plugins isolated",
                "Always, a plugin that cannot be isolated does not run",
              )}
              {isolation(
                "media.isolation",
                "Keep audio work isolated",
                "Always, audio is not touched when it cannot be isolated",
              )}
            </Group>
            <Group title="Limits for each plugin">
              <TextRow
                label="Memory"
                shown={memory ? `${memory} MB` : "Usual for this system"}
                id="plugin-memory"
                field="Memory, MB"
                hint="Empty for what is usual on this system."
                placeholder="Usual"
                stored={memory}
                disabled={server.busy}
                check={(value) => (value.trim() ? wholeNumberProblem(value, 0) : null)}
                onSave={(value) => void server.save({ "plugins.jail.memory_mib": value.trim() })}
              />
              <ProcessorRow
                stored={jail_cpu_cores ?? DEFAULT_CORES}
                most={host_cpu_cores_max && host_cpu_cores_max > 0 ? host_cpu_cores_max : 1}
                disabled={server.busy}
                onSave={(cores) => void server.save({ "plugins.jail.cpu_cores": cores.toFixed(2) })}
              />
              <TextRow
                label="Extra processes"
                shown={processes}
                id="plugin-processes"
                field="Extra processes"
                hint={`Processes and threads beyond the ones a plugin starts with, up to ${MAX_PROCESSES}.`}
                stored={processes}
                disabled={server.busy}
                check={(value) => wholeNumberProblem(value, 0, MAX_PROCESSES)}
                onSave={(value) =>
                  void server.save({ "plugins.jail.extra_processes": value.trim() })
                }
              />
            </Group>
          </>
        );
      }}
    </ServerPageFrame>
  );
}
