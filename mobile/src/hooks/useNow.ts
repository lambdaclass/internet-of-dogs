import { useEffect, useState } from 'react';

/** How often ages ("4 min ago") and the online status are re-evaluated. */
export const NOW_INTERVAL_MS = 15_000;

/**
 * The current time (epoch ms), refreshed every `intervalMs`: a collar that
 * goes quiet sends no event, so only the clock can tell it went offline.
 */
export function useNow(intervalMs: number = NOW_INTERVAL_MS): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(timer);
  }, [intervalMs]);
  return now;
}
