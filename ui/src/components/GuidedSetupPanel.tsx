import { useEffect, useState, type FormEvent } from "react";
import {
  Actions,
  Field,
  Fields,
  Group,
  PageMessages,
  PickField,
  Row,
} from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import { initialDrafts, inputValue } from "@/lib/guidedSetup";
import {
  deprovisionPluginInstance,
  fetchPluginInstanceProvisioning,
  isApiError,
  provisionPluginInstance,
  type InstanceSettingValue,
  type PluginSettingsGroup,
  type ProvisioningView,
} from "@/lib/api";

interface GuidedSetupPanelProps {
  /** Instance group the panel sets up. */
  plugin: PluginSettingsGroup;
  /** Reloads the Settings snapshot after a run. */
  onChanged: () => Promise<void>;
  /** Called on a 401 so the page can return to sign-in. */
  onSessionExpired: () => void;
}

/**
 * The guided setup for an instance whose plugin declares `[provisioning]`:
 * the operator's choices, a link to create a token with the listed
 * permissions, the run, and what the plugin did. A plugin that removes what
 * it created also gets an undo button, to use before the instance is
 * deleted.
 *
 * Renders nothing when the plugin offers no guided setup on this server.
 */
export function GuidedSetupPanel({ plugin, onChanged, onSessionExpired }: GuidedSetupPanelProps) {
  const instanceId = plugin.plugin_instance_id;
  const [table, setTable] = useState<ProvisioningView | null>(null);
  const [inputs, setInputs] = useState<Record<string, string>>({});
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [summary, setSummary] = useState<string[]>([]);

  useEffect(() => {
    if (!instanceId) return;
    let live = true;
    fetchPluginInstanceProvisioning(instanceId)
      .then((found) => {
        if (!live) return;
        setTable(found);
        if (found) setInputs(initialDrafts(found, plugin.settings));
      })
      .catch((err: unknown) => {
        if (!live) return;
        if (isApiError(err) && err.status === 401) onSessionExpired();
        // 409: the plugin is not installed on this server, so its setup
        // cannot run here; the panel stays hidden.
        setTable(null);
      });
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- drafts start from the settings as the panel opened; reloads keep what the operator typed
  }, [instanceId, onSessionExpired]);

  if (!instanceId || !table) return null;

  async function act(action: () => Promise<string[]>) {
    setBusy(true);
    setError(null);
    try {
      setSummary(await action());
      setToken("");
      await onChanged();
    } catch (err) {
      if (isApiError(err) && err.status === 401) {
        onSessionExpired();
        return;
      }
      setError(err instanceof Error ? err.message : "The guided setup failed");
    } finally {
      setBusy(false);
    }
  }

  function run() {
    if (!token.trim()) {
      setError("Paste an API token first.");
      return;
    }
    const chosen: Record<string, InstanceSettingValue> = {};
    for (const [key, draft] of Object.entries(inputs)) {
      const value = inputValue(
        plugin.settings.find((option) => option.key === key),
        draft,
      );
      if (value !== null) chosen[key] = value;
    }
    void act(async () => {
      const done = await provisionPluginInstance(instanceId as string, {
        expected_revision: plugin.config_revision ?? 0,
        token: token.trim(),
        inputs: chosen,
      });
      return done.summary.length ? done.summary : ["Setup finished."];
    });
  }

  function undo() {
    void act(async () => {
      await deprovisionPluginInstance(instanceId as string, token.trim() || undefined);
      return ["Removed what the guided setup created."];
    });
  }

  function onSubmit(event: FormEvent) {
    event.preventDefault();
    run();
  }

  return (
    <Group title="Set it up for me">
      <Row label={`Create what it needs at ${table.provider}`} id="guided-setup">
        <form className="flex flex-col gap-3.5" onSubmit={onSubmit}>
          <p className="max-w-[70ch] text-ink/70">
            Paste an API token and the plugin creates what it needs at {table.provider} and fills in
            its settings. The token is used once and not kept.
            {table.token_url ? (
              <>
                {" "}
                <a
                  className="font-semibold text-teal-text underline"
                  href={table.token_url}
                  target="_blank"
                  rel="noopener noreferrer"
                >
                  Create a token at {table.provider}
                </a>
              </>
            ) : null}
          </p>
          {table.token_permissions.length ? (
            <div className="text-ink/70">
              <p>The token needs these permissions:</p>
              <ul className="list-disc pl-5">
                {table.token_permissions.map((line) => (
                  <li key={line} className="[overflow-wrap:anywhere]">
                    {line}
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
          <fieldset disabled={busy} className="contents">
            <Fields>
              {table.inputs.map((key) => {
                const option = plugin.settings.find((candidate) => candidate.key === key);
                const label = option?.label || key;
                return option?.choices?.length ? (
                  <PickField
                    key={key}
                    label={label}
                    value={inputs[key] ?? ""}
                    onChange={(e) => setInputs({ ...inputs, [key]: e.target.value })}
                  >
                    {option.choices.map((choice) => (
                      <option key={choice.value} value={choice.value}>
                        {choice.label}
                      </option>
                    ))}
                  </PickField>
                ) : (
                  <Field
                    key={key}
                    label={label}
                    value={inputs[key] ?? ""}
                    onChange={(e) => setInputs({ ...inputs, [key]: e.target.value })}
                  />
                );
              })}
              <Field
                label="API token"
                type="password"
                autoComplete="off"
                value={token}
                onChange={(e) => setToken(e.target.value)}
              />
            </Fields>
            <Actions>
              <Button type="submit" variant="secondary">
                Set it up
              </Button>
              {table.deprovision ? (
                <Button
                  type="button"
                  variant="ghost"
                  title="Uses the stored credentials or the token above"
                  onClick={undo}
                >
                  Remove what this created
                </Button>
              ) : null}
            </Actions>
          </fieldset>
          <PageMessages error={error} />
          {summary.length ? (
            <ul aria-label="Guided setup result" className="list-disc pl-5 text-ink">
              {summary.map((line) => (
                <li key={line}>{line}</li>
              ))}
            </ul>
          ) : null}
        </form>
      </Row>
    </Group>
  );
}
