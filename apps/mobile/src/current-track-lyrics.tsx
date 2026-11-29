import React from "react";
import type { PlayerProps } from "./RemotePlayer";
import { useNavigationPreferences } from "./navigation-preferences";
import { useTrackLyrics } from "./use-track-lyrics";

type CurrentLyrics = { uri: string; state: ReturnType<typeof useTrackLyrics> };
const Context = React.createContext<CurrentLyrics | null>(null);

/** One current-song session survives page switches and rotation. It starts at
 * selection, not when a lyric panel appears; changing songs releases it. */
export function CurrentTrackLyricsProvider({ player: p, children }: { player: PlayerProps; children: React.ReactNode }) {
  const preferences = useNavigationPreferences();
  const state = useTrackLyrics({ uri: p.selectedUri, metadataLyrics: p.metadata.lyrics, active: !!p.selectedUri && preferences.onlineLyricsReady, attach: p.attachLyrics,
    onlineEnabled: preferences.onlineLyricsReady && preferences.onlineLyricsEnabled && p.previewMode !== true,
    track: { title: p.metadata.title || "", artist: p.metadata.artist || p.metadata.albumArtist || "", album: p.metadata.album, durationMs: p.metadata.durationMs || p.durationMs } });
  const current = preferences.onlineLyricsReady || !p.selectedUri ? state : { ...state, loading: true };
  return <Context.Provider value={{ uri: p.selectedUri, state: current }}>{children}</Context.Provider>;
}

export function useCurrentTrackLyrics(uri: string) {
  const current = React.useContext(Context);
  return current?.uri === uri ? current.state : null;
}
