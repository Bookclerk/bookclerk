import { useState } from "react";
import { Check, ListPlus } from "lucide-react";
import { Button } from "@/components/ui/button";
import { userFacingApiError } from "@/lib/api";
import { upNext } from "@/lib/upNext";

/**
 * Puts a book at the front of Up next, so it plays when the one playing
 * ends.
 *
 * @param props - The book, and what the button calls to store it (the
 *   page's own list unless a story gives another).
 */
export function PlayNextButton({
  workId,
  title,
  onPlayNext = (id) => upNext.playNext(id),
}: {
  workId: string;
  title: string;
  onPlayNext?: (workId: string) => Promise<void>;
}) {
  const [status, setStatus] = useState<"ready" | "busy" | "done">("ready");
  const [failure, setFailure] = useState<string | null>(null);

  /** Stores it and says how it went. */
  async function put() {
    setStatus("busy");
    setFailure(null);
    try {
      await onPlayNext(workId);
      setStatus("done");
    } catch (err) {
      setFailure(userFacingApiError(err, "Could not put it up next."));
      setStatus("ready");
    }
  }

  return (
    <div className="flex flex-wrap items-center gap-2">
      <Button
        type="button"
        variant="secondary"
        className="min-h-11"
        disabled={status === "busy"}
        onClick={() => void put()}
      >
        {status === "done" ? <Check className="h-4 w-4" /> : <ListPlus className="h-4 w-4" />}
        Play next
      </Button>
      <p role="status" className="text-sm text-ink/70 empty:-ml-2">
        {status === "done" ? `${title} is up next.` : ""}
      </p>
      {failure ? (
        <p role="alert" className="text-sm font-medium text-brick-text">
          {failure}
        </p>
      ) : null}
    </div>
  );
}
