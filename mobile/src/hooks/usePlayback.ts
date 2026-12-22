import { useEffect } from 'react';
import { useStore } from 'zustand';

import { useServices } from '../services';

/** At 1x a whole route takes about a minute, but never less than a fix per second. */
const PLAYBACK_SECONDS_AT_1X = 60;
const MIN_FIXES_PER_SECOND = 1;
/** Ten steps per second look continuous and leave the frames to the map. */
const TICK_MS = 100;
/** A longer gap (the app was suspended) does not make the playback jump. */
const MAX_TICK_MS = 500;

/**
 * Advances the map store's `playbackIndex` over `count` fixes while it is
 * playing, and stops at the last one. It steps through fixes, not through
 * time, so the hours a collar slept do not stall the replay (as on the web
 * dashboard).
 */
export function usePlayback(count: number): void {
  const { mapStore } = useServices();
  const isPlaying = useStore(mapStore, state => state.isPlaying);
  const speed = useStore(mapStore, state => state.playbackSpeed);

  useEffect(() => {
    if (!isPlaying) {
      return;
    }
    const last = count - 1;
    const fixesPerMs =
      (speed * Math.max(MIN_FIXES_PER_SECOND, last / PLAYBACK_SECONDS_AT_1X)) /
      1000;
    let previous = Date.now();
    let progress = 0;
    const timer = setInterval(() => {
      const now = Date.now();
      progress += Math.min(now - previous, MAX_TICK_MS) * fixesPerMs;
      previous = now;
      const steps = Math.floor(progress);
      if (steps === 0) {
        return;
      }
      progress -= steps;
      // Read the index here: the person may have moved it since.
      const { playbackIndex, setPlaybackIndex, setPlaying } =
        mapStore.getState();
      const next = Math.min(last, playbackIndex + steps);
      setPlaybackIndex(next);
      if (next >= last) {
        setPlaying(false);
      }
    }, TICK_MS);
    return () => clearInterval(timer);
  }, [mapStore, isPlaying, speed, count]);
}
