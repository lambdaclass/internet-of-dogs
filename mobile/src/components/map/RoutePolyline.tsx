import React, { memo, useMemo } from 'react';
import { StyleSheet, View } from 'react-native';
import { Marker, Polyline } from 'react-native-maps';

import { decimateRoute } from '../../domain/geo';
import type { TelemetryPoint } from '../../domain/types';
import { useTracksViewChanges } from './useTracksViewChanges';

/** Readable on both Apple's and Google's map, light or dark. */
const ROUTE_COLOR = '#2563eb';
const CASING_COLOR = '#ffffff';
const START_COLOR = '#16a34a';
const END_COLOR = '#0f172a';

const CENTER = { x: 0.5, y: 0.5 };

/**
 * A route's line and its two ends. Memoized on the loaded points, which the
 * playback never changes: the line is thinned and sent to the native map
 * once, however long the replay runs.
 */
export const RoutePolyline = memo(function RoutePolylineView({
  points,
}: {
  /** Oldest first. */
  points: readonly TelemetryPoint[];
}) {
  const coordinates = useMemo(
    () =>
      decimateRoute(points).map(({ latitude, longitude }) => ({
        latitude,
        longitude,
      })),
    [points],
  );
  const start = coordinates[0];
  const end = coordinates[coordinates.length - 1];
  if (start === undefined || end === undefined || coordinates.length < 2) {
    return null;
  }
  return (
    <>
      <Polyline
        coordinates={coordinates}
        strokeColor={CASING_COLOR}
        strokeWidth={8}
        zIndex={1}
      />
      <Polyline
        coordinates={coordinates}
        strokeColor={ROUTE_COLOR}
        strokeWidth={4}
        testID="route-line"
        zIndex={2}
      />
      <RouteEnd coordinate={start} color={START_COLOR} title="Start" />
      <RouteEnd coordinate={end} color={END_COLOR} title="End" />
    </>
  );
});

function RouteEnd({
  coordinate,
  color,
  title,
}: {
  coordinate: { latitude: number; longitude: number };
  color: string;
  title: string;
}) {
  const tracksViewChanges = useTracksViewChanges(color);
  return (
    <Marker
      anchor={CENTER}
      coordinate={coordinate}
      title={title}
      tracksViewChanges={tracksViewChanges}
      zIndex={3}
    >
      <View style={[styles.end, { backgroundColor: color }]} />
    </Marker>
  );
}

const styles = StyleSheet.create({
  end: {
    width: 14,
    height: 14,
    borderRadius: 7,
    borderWidth: 2,
    borderColor: CASING_COLOR,
  },
});
