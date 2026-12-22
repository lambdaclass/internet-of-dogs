/**
 * The panel under the map while a route is replayed: the time range, the
 * route's statistics and the playback controls. The route itself is drawn on
 * the map by `LiveMapScreen`, from the same query and the same store.
 */

import React, { useMemo, useRef } from 'react';
import {
  ActivityIndicator,
  StyleSheet,
  Text,
  View,
  type AccessibilityActionEvent,
  type GestureResponderEvent,
} from 'react-native';
import { useStore } from 'zustand';

import { describeError } from '../../api/client';
import { HISTORY_POINT_LIMIT } from '../../api/queries';
import { ErrorState } from '../../components/common/ErrorState';
import {
  formatBattery,
  formatDateTime,
  formatDistance,
  formatDuration,
  formatSpeed,
} from '../../domain/format';
import { computeRouteStats } from '../../domain/geo';
import type { TelemetryPoint, Uuid } from '../../domain/types';
import { useIsOnline } from '../../hooks/useConnectivity';
import { useHistoryRoute } from '../../hooks/useHistoryRoute';
import { usePlayback } from '../../hooks/usePlayback';
import { useServices } from '../../services';
import {
  HISTORY_RANGES,
  PLAYBACK_SPEEDS,
  type HistoryRange,
  type PlaybackSpeed,
} from '../../state/mapStore';
import { Button } from '../../ui/Button';
import { SegmentedControl } from '../../ui/SegmentedControl';
import { shared, usePalette } from '../../ui/theme';

const RANGE_LABELS: Record<HistoryRange, string> = {
  '1h': '1 h',
  '24h': '24 h',
  '7d': '7 days',
};

const formatPlaybackSpeed = (speed: PlaybackSpeed) => `${speed}x`;

const NO_POINTS: readonly TelemetryPoint[] = [];

export function HistoryPlaybackSheet({
  deviceId,
  name,
}: {
  deviceId: Uuid;
  name: string;
}) {
  const { mapStore } = useServices();
  const colors = usePalette();
  const online = useIsOnline();
  const range = useStore(mapStore, state => state.historyRange);
  const route = useHistoryRoute(deviceId);
  const points = route.data?.points ?? NO_POINTS;
  usePlayback(points.length);

  return (
    <View style={styles.sheet} testID="history-sheet">
      <View style={styles.row}>
        <Text
          accessibilityRole="header"
          numberOfLines={1}
          style={[styles.title, { color: colors.text }]}
        >
          {name}: history
        </Text>
        <Button
          label="Close"
          variant="secondary"
          onPress={() => mapStore.getState().exitHistory()}
          testID="history-close"
        />
      </View>
      <SegmentedControl
        label="Time range"
        options={HISTORY_RANGES}
        value={range}
        onChange={mapStore.getState().setHistoryRange}
        format={option => RANGE_LABELS[option]}
        testID="history-range"
      />
      {route.data === undefined && (route.isError || !online) ? (
        <ErrorState
          title="Could not load the route"
          reason={describeError(route.error)}
          retrying={route.isFetching}
          onRetry={route.refetch}
          testID="history-error"
        />
      ) : route.isPending ? (
        <ActivityIndicator accessibilityLabel="Loading the route" />
      ) : points.length === 0 ? (
        <Text style={{ color: colors.muted }}>
          No fixes in this time range. Try a longer one.
        </Text>
      ) : (
        <Playback points={points} />
      )}
    </View>
  );
}

function Playback({ points }: { points: readonly TelemetryPoint[] }) {
  const { mapStore } = useServices();
  const colors = usePalette();
  const playbackIndex = useStore(mapStore, state => state.playbackIndex);
  const isPlaying = useStore(mapStore, state => state.isPlaying);
  const speed = useStore(mapStore, state => state.playbackSpeed);
  const stats = useMemo(() => computeRouteStats(points), [points]);

  const last = points.length - 1;
  // A refetched route may have fewer fixes than the one being played.
  const index = Math.min(playbackIndex, last);
  const point = points[index];

  const seek = (target: number) => {
    const { setPlaying, setPlaybackIndex } = mapStore.getState();
    setPlaying(false);
    setPlaybackIndex(Math.min(last, target));
  };
  const togglePlay = () => {
    const { setPlaying, setPlaybackIndex } = mapStore.getState();
    if (!isPlaying && index === last) {
      setPlaybackIndex(0);
    }
    setPlaying(!isPlaying);
  };

  return (
    <>
      {points.length >= HISTORY_POINT_LIMIT ? (
        <Text style={{ color: colors.warn }} testID="history-truncated">
          Showing only the first {HISTORY_POINT_LIMIT} fixes of this range. Pick
          a shorter range to see the latest ones.
        </Text>
      ) : null}
      <View style={styles.row}>
        <Stat label="Distance" value={formatDistance(stats.distanceM)} />
        <Stat label="Max speed" value={formatSpeed(stats.maxSpeedMps)} />
        <Stat label="Duration" value={formatDuration(stats.durationMs)} />
        <Stat label="Fixes" value={String(stats.count)} />
      </View>
      <Scrubber index={index} last={last} onSeek={seek} />
      <Text style={{ color: colors.text }} testID="playback-position">
        {[
          formatDateTime(point?.recorded_at),
          formatSpeed(point?.speed_mps),
          formatBattery(point?.battery_pct),
          `${index + 1} / ${points.length}`,
        ].join(' · ')}
      </Text>
      <View style={styles.row}>
        <View style={styles.grow}>
          <Button
            label="Previous"
            variant="secondary"
            disabled={index === 0}
            onPress={() => seek(index - 1)}
            testID="playback-previous"
          />
        </View>
        <View style={styles.grow}>
          <Button
            label={isPlaying ? 'Pause' : 'Play'}
            disabled={last === 0}
            onPress={togglePlay}
            testID="playback-toggle"
          />
        </View>
        <View style={styles.grow}>
          <Button
            label="Next"
            variant="secondary"
            disabled={index === last}
            onPress={() => seek(index + 1)}
            testID="playback-next"
          />
        </View>
      </View>
      <SegmentedControl
        label="Playback speed"
        options={PLAYBACK_SPEEDS}
        value={speed}
        onChange={mapStore.getState().setPlaybackSpeed}
        format={formatPlaybackSpeed}
        testID="playback-speed"
      />
    </>
  );
}

function Stat({ label, value }: { label: string; value: string }) {
  const colors = usePalette();
  return (
    <View accessible style={styles.grow}>
      <Text style={[shared.small, { color: colors.muted }]}>{label}</Text>
      <Text style={[styles.statValue, { color: colors.text }]}>{value}</Text>
    </View>
  );
}

const SCRUBBER_ACTIONS = [{ name: 'increment' }, { name: 'decrement' }];
/** Screen readers move the timeline by this share of the route. */
const SCRUBBER_STEP = 0.05;

/** The timeline: tap or drag to move the playback position. */
function Scrubber({
  index,
  last,
  onSeek,
}: {
  index: number;
  last: number;
  onSeek: (index: number) => void;
}) {
  const colors = usePalette();
  const width = useRef(0);

  const seekToTouch = (event: GestureResponderEvent) => {
    if (width.current > 0) {
      const share = event.nativeEvent.locationX / width.current;
      onSeek(Math.round(Math.min(1, Math.max(0, share)) * last));
    }
  };
  const onAccessibilityAction = (event: AccessibilityActionEvent) => {
    const step = Math.max(1, Math.round(last * SCRUBBER_STEP));
    const forward = event.nativeEvent.actionName === 'increment';
    onSeek(Math.max(0, index + (forward ? step : -step)));
  };

  return (
    <View
      accessible
      accessibilityRole="adjustable"
      accessibilityLabel="Timeline"
      accessibilityValue={{ min: 1, max: last + 1, now: index + 1 }}
      accessibilityActions={SCRUBBER_ACTIONS}
      onAccessibilityAction={onAccessibilityAction}
      onLayout={event => {
        width.current = event.nativeEvent.layout.width;
      }}
      onStartShouldSetResponder={() => true}
      onResponderTerminationRequest={() => false}
      onResponderGrant={seekToTouch}
      onResponderMove={seekToTouch}
      style={styles.scrubber}
      testID="scrubber"
    >
      {/* Touches must hit the scrubber itself: `locationX` is relative to the view hit. */}
      <View
        style={[styles.track, { backgroundColor: colors.border }]}
        pointerEvents="none"
      >
        <View
          style={[
            styles.trackFill,
            {
              backgroundColor: colors.accent,
              width: `${last === 0 ? 100 : (index / last) * 100}%`,
            },
          ]}
        />
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  sheet: {
    padding: 16,
    gap: 12,
  },
  row: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 12,
  },
  grow: {
    flex: 1,
  },
  title: {
    flex: 1,
    fontSize: 18,
    fontWeight: '600',
  },
  statValue: {
    fontSize: 15,
    fontWeight: '600',
  },
  scrubber: {
    height: 32,
    justifyContent: 'center',
  },
  track: {
    height: 6,
    borderRadius: 3,
    overflow: 'hidden',
  },
  trackFill: {
    height: 6,
  },
});
