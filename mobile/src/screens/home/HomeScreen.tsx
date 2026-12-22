/**
 * M1 signed-in overview: the owner, the live-updates connection, and the
 * owner's devices with their latest fix, kept current by the WebSocket
 * (`../../api/wsCacheSync.ts`). The map replaces it in M2.
 */

import React, { useCallback, useState, useSyncExternalStore } from 'react';
import {
  ActivityIndicator,
  RefreshControl,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { useQuery, type UseQueryResult } from '@tanstack/react-query';
import { useStore } from 'zustand';

import { ApiError } from '../../api/client';
import { queryKeys } from '../../api/queryKeys';
import type { ConnectionStatus } from '../../api/ws';
import type {
  Device,
  DevicesResponse,
  TelemetryPoint,
} from '../../domain/types';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { shared, usePalette, type Palette } from '../../ui/theme';

export const STATUS_LABELS: Record<ConnectionStatus, string> = {
  connected: 'Live',
  connecting: 'Connecting…',
  reconnecting: 'Reconnecting…',
  disconnected: 'Offline',
};

function statusColor(status: ConnectionStatus, colors: Palette): string {
  switch (status) {
    case 'connected':
      return colors.ok;
    case 'connecting':
    case 'reconnecting':
      return colors.warn;
    case 'disconnected':
      return colors.error;
  }
}

/** `-34.60370, -58.38160 · ±12 m · 82 %` */
export function describeFix(point: TelemetryPoint): string {
  const parts = [`${point.latitude.toFixed(5)}, ${point.longitude.toFixed(5)}`];
  if (point.accuracy_m !== null) {
    parts.push(`±${Math.round(point.accuracy_m)} m`);
  }
  if (point.battery_pct !== null) {
    parts.push(`${Math.round(point.battery_pct)} %`);
  }
  return parts.join(' · ');
}

function fixTime(point: TelemetryPoint): string {
  const date = new Date(point.recorded_at);
  return Number.isNaN(date.getTime())
    ? point.recorded_at
    : date.toLocaleString();
}

export function HomeScreen() {
  const { api, authStore, liveSocket } = useServices();
  const colors = usePalette();
  const insets = useSafeAreaInsets();
  const owner = useStore(authStore, state => state.owner);
  const error = useStore(authStore, state => state.error);
  const pending = useStore(authStore, state => state.pending);
  const status = useSyncExternalStore(
    liveSocket.onStatusChange,
    liveSocket.getStatus,
  );
  const devices = useQuery({
    queryKey: queryKeys.devices,
    queryFn: api.listDevices,
  });

  // Only a pull shows the spinner, not the refetches live updates trigger.
  const [pulling, setPulling] = useState(false);
  const { refetch } = devices;
  const onPull = useCallback(async () => {
    setPulling(true);
    try {
      await refetch();
    } finally {
      setPulling(false);
    }
  }, [refetch]);

  return (
    <ScrollView
      style={[shared.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={[
        shared.content,
        {
          paddingTop: insets.top + 24,
          paddingBottom: insets.bottom + 24,
          paddingLeft: insets.left + 24,
          paddingRight: insets.right + 24,
        },
      ]}
      refreshControl={
        <RefreshControl refreshing={pulling} onRefresh={onPull} />
      }
    >
      <View style={styles.header}>
        <Text
          accessibilityRole="header"
          style={[shared.title, styles.grow, { color: colors.text }]}
        >
          Internet of Dogs
        </Text>
        <View
          accessible
          accessibilityLabel={`Live updates: ${STATUS_LABELS[status]}`}
          style={styles.badge}
          testID="ws-status"
        >
          <View
            style={[
              styles.dot,
              { backgroundColor: statusColor(status, colors) },
            ]}
          />
          <Text style={{ color: colors.muted }}>{STATUS_LABELS[status]}</Text>
        </View>
      </View>

      <View style={[shared.card, { backgroundColor: colors.card }]}>
        {owner !== null ? (
          <>
            <Text
              style={[styles.ownerName, { color: colors.text }]}
              testID="owner-name"
            >
              {owner.display_name}
            </Text>
            <Text style={{ color: colors.muted }} testID="owner-email">
              {owner.email}
              {owner.role === 'admin' ? ' · admin' : ''}
            </Text>
          </>
        ) : (
          <Text style={{ color: colors.muted }}>
            Signed in. Your account has not loaded yet.
          </Text>
        )}
        {error !== null ? (
          <View style={styles.stack}>
            <Text
              accessibilityRole="alert"
              style={{ color: colors.error }}
              testID="session-error"
            >
              {error}
            </Text>
            <Button
              label="Retry"
              variant="secondary"
              onPress={() => authStore.getState().verifySession()}
            />
          </View>
        ) : null}
      </View>

      <Text style={[shared.sectionTitle, { color: colors.muted }]}>
        Your devices
      </Text>
      <DeviceList devices={devices} colors={colors} />

      <Button
        label="Sign out"
        variant="secondary"
        busy={pending === 'sign_out'}
        onPress={() => authStore.getState().signOut()}
        testID="sign-out"
      />
    </ScrollView>
  );
}

function DeviceList({
  devices,
  colors,
}: {
  devices: UseQueryResult<DevicesResponse>;
  colors: Palette;
}) {
  if (devices.isPending) {
    return <ActivityIndicator />;
  }
  if (devices.isError) {
    return (
      <View style={styles.stack}>
        <Text style={{ color: colors.error }} testID="devices-error">
          Could not load your devices: {devices.error.message}
        </Text>
        <Button
          label="Retry"
          variant="secondary"
          onPress={() => devices.refetch()}
        />
      </View>
    );
  }
  if (devices.data.devices.length === 0) {
    return (
      <Text style={{ color: colors.muted }} testID="devices-empty">
        No devices yet. Add a collar from the web dashboard for now.
      </Text>
    );
  }
  return (
    <View style={styles.list}>
      {devices.data.devices.map(device => (
        <DeviceRow key={device.id} device={device} colors={colors} />
      ))}
    </View>
  );
}

function DeviceRow({ device, colors }: { device: Device; colors: Palette }) {
  const { api } = useServices();
  const latest = useQuery({
    queryKey: queryKeys.latestTelemetry(device.id),
    queryFn: async (): Promise<TelemetryPoint | null> => {
      try {
        return (await api.latestTelemetry(device.id)).telemetry;
      } catch (error) {
        if (error instanceof ApiError && error.isNotFound) {
          return null;
        }
        throw error;
      }
    },
  });
  const point = latest.data;

  return (
    <View
      style={[shared.card, { backgroundColor: colors.card }]}
      testID={`device-${device.id}`}
    >
      <View style={styles.deviceHeader}>
        <Text style={[styles.deviceName, { color: colors.text }]}>
          {device.name}
        </Text>
        {device.is_lost ? (
          <Text style={[styles.lost, { color: colors.error }]}>LOST</Text>
        ) : null}
        <Text style={{ color: colors.muted }}>
          {device.config.tracking_mode.toUpperCase()}
        </Text>
      </View>
      <Text style={[shared.small, shared.mono, { color: colors.muted }]}>
        {device.hardware_id} · battery {device.battery_tier}
      </Text>
      {point === undefined ? (
        latest.isError ? (
          <Text style={{ color: colors.error }}>Last fix unavailable</Text>
        ) : (
          <ActivityIndicator />
        )
      ) : point === null ? (
        <Text style={{ color: colors.muted }} testID={`fix-${device.id}`}>
          No fix yet
        </Text>
      ) : (
        <View testID={`fix-${device.id}`}>
          <Text style={{ color: colors.text }}>{describeFix(point)}</Text>
          <Text style={[shared.small, { color: colors.muted }]}>
            {fixTime(point)}
          </Text>
        </View>
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  header: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 12,
  },
  grow: {
    flex: 1,
  },
  badge: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 6,
  },
  dot: {
    width: 10,
    height: 10,
    borderRadius: 5,
  },
  ownerName: {
    fontSize: 18,
    fontWeight: '600',
  },
  stack: {
    gap: 8,
  },
  list: {
    gap: 12,
  },
  deviceHeader: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  deviceName: {
    flex: 1,
    fontSize: 17,
    fontWeight: '600',
  },
  lost: {
    fontWeight: '700',
  },
});
