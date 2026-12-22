import React from 'react';
import { StyleSheet, View } from 'react-native';
import { Marker } from 'react-native-maps';
import { useStore } from 'zustand';

import type { TelemetryPoint } from '../../domain/types';
import { useServices } from '../../services';
import { useTracksViewChanges } from './useTracksViewChanges';

const CENTER = { x: 0.5, y: 0.5 };

/**
 * Where the pet was at the playback position. It reads the position itself,
 * so a playback step moves this marker without rendering the map screen.
 */
export function PlaybackMarker({
  points,
}: {
  points: readonly TelemetryPoint[];
}) {
  const { mapStore } = useServices();
  const index = useStore(mapStore, state => state.playbackIndex);
  const tracksViewChanges = useTracksViewChanges('playback');
  const point = points[Math.min(index, points.length - 1)];
  if (point === undefined) {
    return null;
  }
  return (
    <Marker
      accessibilityLabel="Playback position"
      anchor={CENTER}
      coordinate={{ latitude: point.latitude, longitude: point.longitude }}
      testID="playback-marker"
      tracksViewChanges={tracksViewChanges}
      zIndex={4}
    >
      <View style={styles.dot} />
    </Marker>
  );
}

const styles = StyleSheet.create({
  dot: {
    width: 24,
    height: 24,
    borderRadius: 12,
    borderWidth: 4,
    borderColor: '#ffffff',
    backgroundColor: '#dc2626',
  },
});
