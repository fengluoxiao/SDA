import React from "react";
import { AppState } from "react-native";
import type { PlayerProps } from "./RemotePlayer";
import { useNavigationPreferences } from "./navigation-preferences";
import { useTrackLyrics } from "./use-track-lyrics";

type CurrentLyrics = { uri: string; state: ReturnType<typeof useTrackLyrics> };
const Context = React.createContext<CurrentLyrics | null>(null);

/** Adopt file-open preparation by content hash before falling back to selection
 * preparation. Pages and rotation share the same current-song session. */
export function CurrentTrackLyricsProvider({ player: p, children }: { player: PlayerProps; children: React.ReactNode }) {
  const preferences = useNavigationPreferences();
  const [, refresh] = React.useState(0);
  const selected = p.queue?.[p.queueIndex];
  const hash = selected?.contentHash || p.selectedUri;
  React.useEffect(() => p.fileOpenLyrics?.subscribe(() => refresh(value => value + 1)), [p.fileOpenLyrics]);
  React.useEffect(() => {
    const options = { ready: preferences.onlineLyricsReady, onlineEnabled: preferences.onlineLyricsEnabled && p.previewMode !== true };
    p.onLyricPreparationPreferences?.(options); p.fileOpenLyrics?.configure(options);
  }, [p.fileOpenLyrics, p.onLyricPreparationPreferences, preferences.onlineLyricsReady, preferences.onlineLyricsEnabled, p.previewMode]);
  React.useEffect(() => { p.fileOpenLyrics?.select(hash); }, [p.fileOpenLyrics, hash]);
  const preparation = p.fileOpenLyrics?.peek(hash);
  const onlineEnabled = preferences.onlineLyricsReady && preferences.onlineLyricsEnabled && p.previewMode !== true;
  const awaitingPreparation = !!p.fileOpenLyrics?.has(hash) && (!preparation || preparation.cancelled || preparation.onlineEnabled !== onlineEnabled);
  const state = useTrackLyrics({ uri: p.selectedUri, metadataLyrics: p.metadata.lyrics, active: !!p.selectedUri && !selected?.preparation && preferences.onlineLyricsReady && !awaitingPreparation, attach: p.attachLyrics,
    preparation,
    onlineEnabled,
    track: { title: p.metadata.title || "", artist: p.metadata.artist || p.metadata.albumArtist || "", album: p.metadata.album, durationMs: p.metadata.durationMs || p.durationMs } });
  React.useEffect(() => {
    let previous = AppState.currentState;
    const subscription = AppState.addEventListener("change", next => {
      const returned = next === "active" && previous !== "active";
      previous = next;
      if (returned) state.retryOnline();
    });
    return () => subscription.remove();
  }, [state.retryOnline]);
  const current = (preferences.onlineLyricsReady && !awaitingPreparation) || !p.selectedUri ? state : { ...state, loading: true };
  return <Context.Provider value={{ uri: p.selectedUri, state: current }}>{children}</Context.Provider>;
}

export function useCurrentTrackLyrics(uri: string) {
  const current = React.useContext(Context);
  return current?.uri === uri ? current.state : null;
}
