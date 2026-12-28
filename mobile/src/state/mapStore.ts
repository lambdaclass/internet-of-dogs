/**
 * The map's UI state: the selected pet, whether the camera follows it,
 * whether the person may be shown, and the history playback. Server data (devices, fixes, routes) stays in the
 * TanStack Query cache; the store only says what to show of it.
 *
 * Like the session store it is created (`createMapStore`) with the app's
 * services, so each test has its own.
 */

import { createStore, type StoreApi } from 'zustand/vanilla';

import type { Uuid } from '../domain/types';

export type MapMode = 'live' | 'history';

export const HISTORY_RANGES = ['1h', '24h', '7d'] as const;
export type HistoryRange = (typeof HISTORY_RANGES)[number];

export const HISTORY_RANGE_MS: Record<HistoryRange, number> = {
  '1h': 60 * 60_000,
  '24h': 24 * 60 * 60_000,
  '7d': 7 * 24 * 60 * 60_000,
};

export const PLAYBACK_SPEEDS = [1, 2, 5] as const;
export type PlaybackSpeed = (typeof PLAYBACK_SPEEDS)[number];

export interface MapData {
  /** The pet chosen by the person; `null` until then (the map shows the first). */
  selectedDeviceId: Uuid | null;
  /** Whether the camera stays on the selected pet as its fixes arrive. */
  followMode: boolean;
  /**
   * The person let the app use their location, as of the last time they
   * pressed "Center on me" on either map.
   */
  userLocationGranted: boolean;
  mapMode: MapMode;
  historyRange: HistoryRange;
  /**
   * The end of the history range (epoch ms), fixed when the range is picked:
   * a range that moved with the clock would be a new request every render.
   */
  historyTo: number;
  /** The fix shown by the playback, as an index into the loaded route. */
  playbackIndex: number;
  isPlaying: boolean;
  playbackSpeed: PlaybackSpeed;
}

export interface MapState extends MapData {
  /** Show this pet: the camera goes to it and follows it again. */
  selectDevice(deviceId: Uuid): void;
  setFollowMode(followMode: boolean): void;
  setUserLocationGranted(granted: boolean): void;
  /** Replay this pet's route, from the start of the range ending now. */
  enterHistory(deviceId: Uuid): void;
  /** Back to the live map, following the pet. */
  exitHistory(): void;
  setHistoryRange(range: HistoryRange): void;
  setPlaybackIndex(index: number): void;
  setPlaying(isPlaying: boolean): void;
  setPlaybackSpeed(speed: PlaybackSpeed): void;
  /** Forget everything (sign-out). */
  reset(): void;
}

export type MapStore = StoreApi<MapState>;

const INITIAL: MapData = {
  selectedDeviceId: null,
  followMode: true,
  userLocationGranted: false,
  mapMode: 'live',
  historyRange: '1h',
  historyTo: 0,
  playbackIndex: 0,
  isPlaying: false,
  playbackSpeed: 1,
};

const REWOUND = { playbackIndex: 0, isPlaying: false } as const;

export function createMapStore(now: () => number = Date.now): MapStore {
  return createStore<MapState>()(set => ({
    ...INITIAL,
    selectDevice: deviceId =>
      set(state => ({
        selectedDeviceId: deviceId,
        followMode: true,
        // Another pet's route starts over; the same pet's goes on.
        ...(deviceId === state.selectedDeviceId ? {} : REWOUND),
      })),
    setFollowMode: followMode => set({ followMode }),
    setUserLocationGranted: userLocationGranted => set({ userLocationGranted }),
    enterHistory: deviceId =>
      set({
        ...REWOUND,
        selectedDeviceId: deviceId,
        mapMode: 'history',
        historyTo: now(),
      }),
    exitHistory: () => set({ ...REWOUND, mapMode: 'live', followMode: true }),
    setHistoryRange: historyRange =>
      set({ ...REWOUND, historyRange, historyTo: now() }),
    setPlaybackIndex: index =>
      set({ playbackIndex: Math.max(0, Math.trunc(index)) }),
    setPlaying: isPlaying => set({ isPlaying }),
    setPlaybackSpeed: playbackSpeed => set({ playbackSpeed }),
    reset: () => set(INITIAL),
  }));
}
