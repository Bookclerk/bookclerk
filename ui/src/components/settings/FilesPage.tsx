import { useState, type FormEvent } from "react";
import {
  Actions,
  Field,
  Fields,
  Group,
  Note,
  PickRow,
  Row,
  SwitchRow,
} from "@/components/settings/rows";
import { ServerPageFrame } from "@/components/settings/ServerPageFrame";
import type { ServerSettings } from "@/components/settings/useServerSettings";
import { Button } from "@/components/ui/button";
import type { OutputExample } from "@/lib/api";
import { useStoredDraft } from "@/lib/hooks";

/** A choice: the stored value and what the page calls it. */
type Choice = readonly [value: string, label: string];

/** The file a book is saved as. */
const FORMATS: readonly Choice[] = [
  ["enriched_m4b", "M4B, one file with chapters"],
  ["single_mp3", "MP3, one file"],
  ["split_mp3_by_chapter", "MP3, a file for each chapter"],
  ["opus", "Opus, one small file"],
  ["none", "As the store sent it"],
];

/** The built-in ways of naming. */
const NAMES: readonly Choice[] = [
  ["audiobookshelf", "By author and series, for Audiobookshelf"],
  ["classic", "By title, as Libation did"],
];

const COVER_SIZES: readonly Choice[] = [
  ["native", "Original"],
  ["1215", "1215 pixels"],
  ["500", "500 pixels"],
];

const CHAPTER_FILES: readonly Choice[] = [
  ["off", "None"],
  ["tree", "Nested, as the store lists them"],
  ["flat", "One plain list"],
  ["both", "Both"],
];

const PARTLY_STORED: readonly Choice[] = [
  ["sync_missing", "Copy it to the others"],
  ["refetch_missing", "Acquire it again for the others"],
  ["refetch_all", "Acquire it again everywhere"],
];

const DELETED_OUTSIDE: readonly Choice[] = [
  ["mark_missing", "Mark it as missing"],
  ["restore", "Write it again"],
];

/** A switch of the page: its key, its name and a line under it. */
type Switch = readonly [key: string, label: string, sub?: string];

const SAVED_WITH: readonly Switch[] = [
  ["output.fixup_metadata", "Tags, cover and chapters inside the file"],
  ["output.download_cover", "Cover picture"],
  ["output.download_pdf", "Companion PDF", "When the store has one"],
  ["output.create_cue", "Cue sheet"],
  ["output.save_metadata_json", "Book details as JSON"],
];

const AUDIO: readonly Switch[] = [
  ["output.widevine", "Prefer Widevine", "Audible's other delivery, often better quality"],
  ["output.xhe_aac", "Prefer xHE-AAC with Widevine"],
  [
    "output.keep_codec_in_m4b",
    "Keep unusual audio as it is in M4B",
    "Opus, FLAC, ALAC, E-AC-3 and AC-4. Some players cannot play it. Off turns it into AAC, which every player plays",
  ],
];

/**
 * Where a new book would be saved, as the server names it.
 *
 * @param props - The sample book's folders and file.
 */
function ExamplePath({ example }: { example: OutputExample }) {
  return (
    <div className="space-y-1 rounded-xl bg-ink/5 px-4.5 py-3.5">
      <p className="text-ink/70">A new book will be saved as</p>
      <p className="font-mono text-base/6.5 text-ink [overflow-wrap:anywhere]">
        {example.folders.length > 0 ? (
          <span className="block">{example.folders.join(" / ")} /</span>
        ) : null}
        <strong className={example.folders.length > 0 ? "block pl-5.5" : "block"}>
          {example.file}
        </strong>
      </p>
    </div>
  );
}

/**
 * The operator's own templates, saved together: they can be refused as a
 * pair, since between them they must keep two editions apart.
 *
 * @param props - The stored templates, empty for the built-in naming.
 */
function TemplatesRow({
  folder: storedFolder,
  file: storedFile,
  disabled,
  onSave,
}: {
  folder: string;
  file: string;
  disabled: boolean;
  onSave: (folder: string, file: string) => void;
}) {
  const [folder, setFolder] = useStoredDraft(storedFolder);
  const [file, setFile] = useStoredDraft(storedFile);
  const changed = folder !== storedFolder || file !== storedFile;
  function onSubmit(event: FormEvent) {
    event.preventDefault();
    if (changed) onSave(folder.trim(), file.trim());
  }
  return (
    <Row
      label="Name it myself"
      value={storedFolder || storedFile ? "On" : "Off"}
      id="name-it-myself"
    >
      <form className="flex flex-col gap-3.5" onSubmit={onSubmit}>
        <fieldset disabled={disabled} className="contents">
          <Fields>
            <Field
              label="Folder"
              hint="Empty follows the choice above."
              placeholder="<first author>/<title short>"
              value={folder}
              autoComplete="off"
              spellCheck={false}
              onChange={(e) => setFolder(e.target.value)}
            />
            <Field
              label="File"
              hint="Without the ending, such as .m4b."
              placeholder="<title> [<call number>]"
              value={file}
              autoComplete="off"
              spellCheck={false}
              onChange={(e) => setFile(e.target.value)}
            />
          </Fields>
          <p className="max-w-[70ch] text-ink/70">
            One of the two must contain <code className="font-mono">&lt;call number&gt;</code>, so
            that two recordings of a book never share a name.
          </p>
          <Actions>
            <Button type="submit" variant="secondary" disabled={!changed}>
              Save
            </Button>
          </Actions>
        </fieldset>
      </form>
    </Row>
  );
}

/**
 * Settings, Files and names: how a book is saved, everywhere it is stored.
 * One document of the library, so every branch follows it.
 *
 * @param props - The server's settings.
 */
export function FilesPage({ server }: { server: ServerSettings }) {
  const [checking, setChecking] = useState(false);
  return (
    <ServerPageFrame
      title="Files and names"
      sub="How a book is saved, everywhere it is stored."
      server={server}
    >
      {({ settings, output_revision, output_example }) => {
        // Without a revision the server could not read the document: the rows
        // would show blanks rather than what is stored, so none is shown.
        if (output_revision === undefined) {
          return (
            <Note
              tone="warn"
              actions={
                <Button
                  type="button"
                  variant="secondary"
                  disabled={checking}
                  onClick={() => {
                    setChecking(true);
                    void server.refresh().finally(() => setChecking(false));
                  }}
                >
                  Try again
                </Button>
              }
            >
              <p role="alert">
                These settings are kept in the library&apos;s database, which could not be read just
                now.
              </p>
            </Note>
          );
        }
        const pick = (key: string, label: string, choices: readonly Choice[], sub?: string) => {
          const value = settings[key] ?? "";
          return (
            <PickRow
              key={key}
              label={label}
              sub={sub}
              value={value}
              disabled={server.busy}
              onChange={(e) => void server.save({ [key]: e.target.value })}
            >
              {/* A value set elsewhere that the page has no name for. */}
              {choices.some(([known]) => known === value) ? null : (
                <option value={value}>{value || "Not set"}</option>
              )}
              {choices.map(([choice, name]) => (
                <option key={choice} value={choice}>
                  {name}
                </option>
              ))}
            </PickRow>
          );
        };
        const toggle = ([key, label, sub]: Switch) => (
          <SwitchRow
            key={key}
            label={label}
            sub={sub}
            checked={settings[key] === "true"}
            disabled={server.busy}
            onChange={(on) => void server.save({ [key]: String(on) })}
          />
        );
        return (
          <>
            {output_example ? <ExamplePath example={output_example} /> : null}
            <Group title="Book file">
              {pick("output.format", "Format", FORMATS)}
              {pick("output.naming_profile", "Names", NAMES)}
              <TemplatesRow
                folder={settings["output.folder_template"] ?? ""}
                file={settings["output.file_template"] ?? ""}
                disabled={server.busy}
                onSave={(folder, file) =>
                  void server.save({
                    "output.folder_template": folder,
                    "output.file_template": file,
                  })
                }
              />
              {pick("output.cover_size", "Cover size", COVER_SIZES)}
              {pick("output.chapter_json", "Chapter file", CHAPTER_FILES)}
            </Group>
            <Group title="Saved with each book">{SAVED_WITH.map(toggle)}</Group>
            <Group title="When storage and library differ">
              {pick("output.multi_destination", "Only some places have the book", PARTLY_STORED)}
              {pick(
                "output.missing_files",
                "A file was deleted outside Bookclerk",
                DELETED_OUTSIDE,
                "A patron can ask again for a book marked as missing",
              )}
              {toggle([
                "output.overwrite_existing",
                "Acquire again even when it is already stored",
              ])}
            </Group>
            <Group title="Audio quality">{AUDIO.map(toggle)}</Group>
          </>
        );
      }}
    </ServerPageFrame>
  );
}
