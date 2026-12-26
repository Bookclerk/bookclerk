/**
 * A plugin that keeps a value in its KV namespace and in its own database.
 *
 * `tests/workerd_durable_state.rs` runs one job per host process: each says
 * what the bindings held when it started, then stores the job's `to`. The
 * isolate's own memory is reported too, to show that a restart lost it. The
 * database's schema comes from a `.json` module.
 */

import { BookclerkEntrypoint, StorageEntrypoint } from "@bookclerk/plugin-sdk/workerd";
import migrations from "./migrations.json";

/** What this isolate remembers without a binding. */
let memory = null;

export class Storage extends StorageEntrypoint {
  async head() {
    return null;
  }
  async list() {
    return { objects: [] };
  }
}

export default class DurableState extends BookclerkEntrypoint {
  async describe() {
    return { displayName: "Durable state fixture" };
  }

  databaseMigrations(binding) {
    return binding === "DB" ? migrations : [];
  }

  async job(job) {
    const { to } = job.json();
    const rows = await this.env.DB.prepare("SELECT body FROM kept ORDER BY id").all();
    const found = {
      kv: await this.env.KV.get("value"),
      db: rows.results.map((row) => row.body.value),
      memory,
    };
    memory = to;
    await this.env.KV.put("value", to);
    await this.env.DB.prepare("INSERT INTO kept (body) VALUES (?)").bind({ kind: "text", value: to }).run();
    return { message: JSON.stringify(found), bytesCopied: 0 };
  }
}
