import { useCallback, useEffect, useRef } from "react";
import { FullPlayer, FullSample } from "@/components/player/FullPlayer";
import { MiniPlayer, MiniSample } from "@/components/player/MiniPlayer";
import { goOnWhenBookEnds, resumeLastBook } from "@/lib/goOn";
import { closePlayer, openPlayer, usePlayerView, type PlayerList } from "@/lib/playerAddress";
import { usePlayerLayout } from "@/lib/playerLayout";
import { usePlayerSettings } from "@/lib/playerSettings";
import { useServerCan } from "@/lib/serverCan";
import { usePlayerExtras } from "@/lib/usePlayerExtras";
import { usePlayerState, useSampleState, webPlayer, webSamplePlayer } from "@/lib/webPlayer";

/**
 * The player along the bottom of every screen while a book or a sample is
 * loaded, and the full player it opens. Renders nothing with neither
 * loaded.
 *
 * A sample takes the player while it is loaded (starting one pauses the
 * book); stopping it, or starting the book, gives it back to the book.
 * Leaving the signed-in app (signing out) stops both.
 *
 * The full player has an address (`?player=`), so a reload opens it again
 * on the last unfinished book, paused.
 */
export function PlayerBar() {
  const player = webPlayer();
  const sample = webSamplePlayer();
  const state = usePlayerState();
  const sampleState = useSampleState();
  const settings = usePlayerSettings();
  const layout = usePlayerLayout();
  const view = usePlayerView();
  const canPlay = useServerCan().play;
  const { extras, actions } = usePlayerExtras(
    state.target,
    state.language,
    state.status === "playing",
  );
  const loaded = state.target !== null || sampleState.target !== null;
  useEffect(
    () => () => {
      sample.stop();
      void player.stop();
    },
    [player, sample],
  );
  useEffect(goOnWhenBookEnds, []);
  const open = view !== null;
  useEffect(() => {
    if (!open || loaded) return;
    let live = true;
    // No book is stored on this server to go on with.
    if (!canPlay) {
      closePlayer();
      return;
    }
    // Nothing plays here: a reload, a link to the player, or Forward to it.
    void resumeLastBook(() => live).then((found) => {
      if (live && !found) closePlayer();
    });
    return () => {
      live = false;
    };
    // Only arriving on the address asks for a book, not stopping one.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);
  const wasLoaded = useRef(false);
  useEffect(() => {
    // Stopping what plays leaves nothing for the full player to show.
    if (wasLoaded.current && !loaded) closePlayer();
    wasLoaded.current = loaded;
  }, [loaded]);
  const onList = useCallback((list: PlayerList | null) => openPlayer(list ?? undefined), []);

  if (sampleState.target) {
    const shared = {
      sample,
      state: sampleState,
      skipSeconds: settings.skipSeconds,
      layout,
      onBook: actions.openBook,
    };
    return (
      <>
        <MiniSample {...shared} onOpen={() => openPlayer()} />
        {view ? <FullSample {...shared} onClose={closePlayer} /> : null}
      </>
    );
  }
  const shared = { player, state, settings, extras, actions, layout };
  return (
    <>
      <MiniPlayer {...shared} onOpen={openPlayer} />
      {view && state.target ? (
        <FullPlayer {...shared} view={view} onList={onList} onClose={closePlayer} />
      ) : null}
    </>
  );
}
