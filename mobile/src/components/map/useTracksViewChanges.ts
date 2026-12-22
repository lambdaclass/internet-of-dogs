import { useEffect, useState } from 'react';

/** Long enough for the marker's view to be laid out and drawn once. */
const DRAW_MS = 500;

/**
 * `tracksViewChanges` for a `<Marker>` with a custom view: `true` only just
 * after `appearance` (anything that identifies how it looks) changes. Google
 * Maps draws such markers from a bitmap, and redrawing every one on every
 * frame, the default, is what makes maps with several markers stutter.
 */
export function useTracksViewChanges(appearance: string): boolean {
  const [drawn, setDrawn] = useState<string | null>(null);
  useEffect(() => {
    const timer = setTimeout(() => setDrawn(appearance), DRAW_MS);
    return () => clearTimeout(timer);
  }, [appearance]);
  return drawn !== appearance;
}
