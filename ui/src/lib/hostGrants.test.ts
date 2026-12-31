import { describe, expect, it } from "vitest";
import { bindingLabel, bindingText, hostEnvVariable, hostValueReasons } from "./hostGrants";

describe("host value grants", () => {
  it("names the prefixed variable the host reads", () => {
    expect(hostEnvVariable("s3", "AWS_PROFILE")).toBe("BOOKCLERK_PLUGIN_S3__AWS_PROFILE");
    expect(bindingLabel("host_env:AWS_PROFILE", "s3")).toEqual({
      label: "Read the value you set for AWS_PROFILE",
      detail: "BOOKCLERK_PLUGIN_S3__AWS_PROFILE",
    });
    expect(bindingLabel("host_env:X", undefined).detail).toBe("BOOKCLERK_PLUGIN_<ID>__X");
  });

  it("shows file paths as read-only and leaves other bindings alone", () => {
    expect(bindingLabel("host_file:~/.aws", "s3")).toEqual({
      label: "Read this file or folder (read-only)",
      detail: "~/.aws",
    });
    expect(bindingLabel("media_host:*.cdn.example", "libro")).toEqual({
      label: "Let Bookclerk download covers, pictures and samples from this site",
      detail: "*.cdn.example",
    });
    expect(bindingLabel("secrets", "s3")).toEqual({ label: "secrets" });
    expect(bindingLabel("metrics:DOWNLOADS", "libro", { DOWNLOADS: ["store", "format"] })).toEqual({
      label: "Send custom metrics to your observability destinations, labelled by store, format",
      detail: "DOWNLOADS",
    });
    expect(bindingLabel("metrics:ERRORS", "libro").label).toBe(
      "Send custom metrics to your observability destinations",
    );
  });

  it("names the bucket binding a storage folder", () => {
    expect(bindingLabel("bucket:FILES", "store")).toEqual({
      label: "Read and write files in a folder of a storage destination",
      detail: "FILES",
    });
  });

  it("names the webhook a plugin answers", () => {
    expect(bindingLabel("webhook_respond:interactions", "discord")).toEqual({
      label: "Answer requests that an outside service sends to this webhook",
      detail: "interactions",
    });
  });

  it("names each webhook, namespace and notification type", () => {
    expect(bindingLabel("webhook:events", "shop")).toEqual({
      label: "Receive requests that outside services send to this public address",
      detail: "events",
    });
    expect(bindingLabel("kv:CURSORS", "shop")).toEqual({
      label: "Keep its own data in the library",
      detail: "CURSORS",
    });
    expect(bindingLabel("notify:expiring", "shop")).toEqual({
      label: "Send people of the library this type of notification",
      detail: "expiring",
    });
  });

  it("lists a reason only for the kinds requested", () => {
    expect(hostValueReasons(["secrets"], { hostEnvReason: "a", mediaHostsReason: "b" })).toEqual(
      [],
    );
    expect(
      hostValueReasons(["host_env:A", "host_file:~/x", "media_host:*.cdn.example"], {
        hostEnvReason: " AWS chain. ",
        hostFilesReason: null,
        mediaHostsReason: "Its covers.",
      }),
    ).toEqual([
      "Values you set: AWS chain.",
      "Files: no reason given",
      "Covers and samples: Its covers.",
    ]);
  });

  it("gives a compact list the detail, the wording or the token", () => {
    expect(bindingText("host_file:~/.aws", "s3")).toEqual({ text: "~/.aws", mono: true });
    expect(bindingText("secrets", "s3")).toEqual({ text: "secrets", mono: true });
    expect(bindingText("gpu", "transcriber")).toEqual({
      text: "Compute on this computer's graphics card, which opens its driver to the plugin",
      mono: false,
    });
    expect(bindingText("metrics:DOWNLOADS", "libro", { DOWNLOADS: ["store"] })).toEqual({
      text: "DOWNLOADS",
      mono: true,
    });
  });

  it("names the graphics card and its reason", () => {
    expect(bindingLabel("gpu", "transcriber")).toEqual({
      label: "Compute on this computer's graphics card, which opens its driver to the plugin",
    });
    expect(hostValueReasons(["gpu"], { gpuReason: " Faster transcripts. " })).toEqual([
      "Graphics card: Faster transcripts.",
    ]);
    expect(hostValueReasons(["gpu"], {})).toEqual(["Graphics card: no reason given"]);
    expect(hostValueReasons(["gpus"], { gpuReason: "x" })).toEqual([]);
  });
});
