import { useCallback, useSyncExternalStore } from 'react';

/**
 * Whole seconds until `time` (epoch ms), rounded up; `0` once reached. Only
 * renders again while it counts down.
 */
export function useSecondsUntil(time: number): number {
  const subscribe = useCallback(
    (onChange: () => void) => {
      if (time <= Date.now()) {
        return () => {};
      }
      const timer = setInterval(() => {
        onChange();
        if (time <= Date.now()) {
          clearInterval(timer);
        }
      }, 1000);
      return () => clearInterval(timer);
    },
    [time],
  );
  return useSyncExternalStore(subscribe, () =>
    Math.max(0, Math.ceil((time - Date.now()) / 1000)),
  );
}
