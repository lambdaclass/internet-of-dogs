import React, { memo } from 'react';
import { Marker } from 'react-native-maps';

import { formatReportKind } from '../../domain/community';
import type { CommunityReport, Uuid } from '../../domain/types';
import { usePalette } from '../../ui/theme';
import { LabeledPin, PIN_TIP, pinCenterOffset } from './LabeledPin';
import { useTracksViewChanges } from './useTracksViewChanges';

/** Neither is a color of `CommunityMarker`: no collar says where these dogs are. */
const LOOKS = {
  lost: { color: '#c2410c', symbol: '?' },
  found: { color: '#1d4ed8', symbol: '✓' },
} as const;

export interface CommunityReportMarkerProps {
  /** Must keep its identity while unchanged: the marker is memoized. */
  report: CommunityReport;
  selected: boolean;
  /** Must be stable, like `report`. */
  onSelect: (reportId: Uuid) => void;
}

/**
 * A dog that somebody lost (orange, `?`) or found (blue, `✓`), in a square pin
 * where they said it was. Tapping it selects it.
 */
export const CommunityReportMarker = memo(function CommunityReportMarkerView({
  report,
  selected,
  onSelect,
}: CommunityReportMarkerProps) {
  const colors = usePalette();
  const { id, kind, pet_name, latitude, longitude } = report;
  const { color, symbol } = LOOKS[kind];
  const text = [kind.toUpperCase(), pet_name ?? 'dog'].join(' ');
  const tracksViewChanges = useTracksViewChanges(
    `${text}|${selected}|${colors.card}`,
  );

  return (
    <Marker
      accessibilityLabel={
        pet_name === null
          ? `${formatReportKind(kind)}, report`
          : `${pet_name}, ${kind} dog report`
      }
      accessibilityState={{ selected }}
      anchor={PIN_TIP}
      centerOffset={pinCenterOffset('square')}
      coordinate={{ latitude, longitude }}
      identifier={id}
      onPress={() => onSelect(id)}
      testID={`report-${id}`}
      tracksViewChanges={tracksViewChanges}
      zIndex={selected ? 4 : 3}
    >
      <LabeledPin
        label={text}
        color={color}
        labelColor={selected ? color : colors.text}
        symbol={symbol}
      />
    </Marker>
  );
});
