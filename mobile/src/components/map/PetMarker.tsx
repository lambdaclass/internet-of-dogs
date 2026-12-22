import React, { memo } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { Marker } from 'react-native-maps';

import { formatTrackingMode } from '../../domain/format';
import type { TrackingMode, Uuid } from '../../domain/types';
import { usePalette } from '../../ui/theme';
import { useTracksViewChanges } from './useTracksViewChanges';

export interface PetMarkerProps {
  deviceId: Uuid;
  name: string;
  latitude: number;
  longitude: number;
  trackingMode: TrackingMode;
  online: boolean;
  lowBattery: boolean;
  lost: boolean;
  selected: boolean;
  /** Must be stable: the marker is memoized. */
  onSelect: (deviceId: Uuid) => void;
}

/**
 * One pet on the map: a ring colored by status (lost, online or offline), and
 * badges for a mode other than `normal`, a low battery and a lost report.
 * Memoized with plain props, so a fix from one collar redraws one marker.
 */
export const PetMarker = memo(function PetMarkerView({
  deviceId,
  name,
  latitude,
  longitude,
  trackingMode,
  online,
  lowBattery,
  lost,
  selected,
  onSelect,
}: PetMarkerProps) {
  const colors = usePalette();
  const mode = formatTrackingMode(trackingMode);
  const statusColor = lost ? colors.error : online ? colors.ok : colors.muted;
  const label = [
    name,
    lost ? 'lost' : null,
    online ? 'online' : 'offline',
    `${mode} mode`,
    lowBattery ? 'low battery' : null,
  ]
    .filter(part => part !== null)
    .join(', ');
  const tracksViewChanges = useTracksViewChanges(
    `${label}|${selected}|${colors.card}`,
  );

  return (
    <Marker
      accessibilityLabel={label}
      anchor={CENTER}
      coordinate={{ latitude, longitude }}
      identifier={deviceId}
      onPress={() => onSelect(deviceId)}
      testID={`marker-${deviceId}`}
      tracksViewChanges={tracksViewChanges}
      zIndex={selected ? 2 : 1}
    >
      <View style={styles.marker}>
        <View
          style={[
            styles.ring,
            { backgroundColor: colors.card, borderColor: statusColor },
            selected ? styles.selected : null,
          ]}
        >
          <Text style={[styles.initial, { color: colors.text }]}>
            {name.trim().charAt(0).toUpperCase()}
          </Text>
        </View>
        <View style={styles.badges}>
          {lost ? <Badge text="LOST" color={colors.error} /> : null}
          {trackingMode === 'normal' ? null : (
            <Badge text={mode.toUpperCase()} color={colors.accent} />
          )}
          {lowBattery ? <Badge text="LOW" color={colors.warn} /> : null}
        </View>
      </View>
    </Marker>
  );
});

function Badge({ text, color }: { text: string; color: string }) {
  const colors = usePalette();
  return (
    <Text
      style={[
        styles.badge,
        { color, borderColor: color, backgroundColor: colors.card },
      ]}
    >
      {text}
    </Text>
  );
}

const CENTER = { x: 0.5, y: 0.5 };

const styles = StyleSheet.create({
  // Fixed size, so the ring stays centered on the fix whatever the badges.
  marker: {
    width: 120,
    height: 80,
    alignItems: 'center',
    justifyContent: 'center',
  },
  ring: {
    width: 36,
    height: 36,
    borderRadius: 18,
    borderWidth: 3,
    alignItems: 'center',
    justifyContent: 'center',
  },
  selected: {
    borderWidth: 6,
    width: 44,
    height: 44,
    borderRadius: 22,
  },
  initial: {
    fontSize: 16,
    fontWeight: '700',
  },
  badges: {
    position: 'absolute',
    bottom: 0,
    flexDirection: 'row',
    gap: 2,
  },
  badge: {
    fontSize: 9,
    fontWeight: '700',
    borderWidth: 1,
    borderRadius: 4,
    paddingHorizontal: 3,
    overflow: 'hidden',
  },
});
