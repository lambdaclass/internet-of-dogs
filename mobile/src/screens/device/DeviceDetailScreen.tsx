/**
 * One collar: marking its pet as a favorite, ringing it, the way to its map
 * and history, what the server knows about it, reporting its pet lost, its
 * tracking mode and reporting intervals, who sees it on the community map, a
 * new upload token, and deleting it.
 */

import React, { useState } from 'react';
import {
  ActivityIndicator,
  Alert,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from 'react-native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { ApiError, describeError } from '../../api/client';
import { queryKeys } from '../../api/queryKeys';
import { applyWsEvent } from '../../api/wsCacheSync';
import { ErrorState } from '../../components/common/ErrorState';
import { FavoriteButton } from '../../components/device/FavoriteButton';
import { IntervalsSection } from '../../components/device/IntervalsSection';
import { LostPetSection } from '../../components/device/LostPetSection';
import { RingButton } from '../../components/device/RingButton';
import { SharingSection } from '../../components/device/SharingSection';
import { TokenReveal } from '../../components/device/TokenReveal';
import { formatAgo, formatTrackingMode } from '../../domain/format';
import type { BatteryTier, Device, TrackingMode } from '../../domain/types';
import { useIsOnline } from '../../hooks/useConnectivity';
import { useDevices } from '../../hooks/useDevices';
import { useNow } from '../../hooks/useNow';
import { useRing } from '../../hooks/useRing';
import { showPetHistory, showPetOnMap } from '../../navigation/navigationRef';
import type { RootStackParamList } from '../../navigation/types';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { SegmentedControl } from '../../ui/SegmentedControl';
import { shared, usePalette } from '../../ui/theme';

const TRACKING_MODES: readonly TrackingMode[] = ['normal', 'live', 'eco'];

const BATTERY_TIER_LABELS: Record<BatteryTier, string> = {
  normal: 'Normal',
  low: 'Low',
  critical: 'Critical',
};

type Props = NativeStackScreenProps<RootStackParamList, 'DeviceDetail'>;

export function DeviceDetailScreen({ navigation, route }: Props) {
  const { deviceId } = route.params;
  const { api } = useServices();
  const queryClient = useQueryClient();
  const colors = usePalette();
  const insets = useSafeAreaInsets();
  const online = useIsOnline();
  const devices = useDevices();
  const device = devices.data?.devices.find(({ id }) => id === deviceId);

  const remove = useMutation({
    mutationFn: async () => {
      try {
        await api.deleteDevice(deviceId);
      } catch (error) {
        // Already deleted, e.g. from the web dashboard: the same outcome.
        if (!(error instanceof ApiError && error.isNotFound)) {
          throw error;
        }
      }
    },
    onSuccess: () => {
      if (navigation.isFocused()) {
        navigation.goBack();
      }
      applyWsEvent(queryClient, {
        type: 'device_deleted',
        device_id: deviceId,
      });
      // Only the list: the prefix would also refetch every pet's data.
      return queryClient.invalidateQueries({
        queryKey: queryKeys.devices,
        exact: true,
      });
    },
  });

  const confirmDelete = () =>
    Alert.alert(
      'Delete this collar?',
      `${
        device?.name ?? 'The pet'
      }'s location history, safe zones and alerts are deleted with it. This cannot be undone.`,
      [
        { text: 'Cancel', style: 'cancel' },
        {
          text: 'Delete',
          style: 'destructive',
          onPress: () => remove.mutate(),
        },
      ],
    );

  // `device_deleted` may arrive before the reply to our own request.
  if (device === undefined) {
    const loading = devices.isPending || remove.isPending || remove.isSuccess;
    return (
      <View style={[shared.screen, shared.content]}>
        {devices.data === undefined && (devices.isError || !online) ? (
          <ErrorState
            title="Could not load the collar"
            reason={describeError(devices.error)}
            retrying={devices.isFetching}
            onRetry={devices.refetch}
            testID="collar-error"
          />
        ) : loading ? (
          <ActivityIndicator accessibilityLabel="Loading the collar" />
        ) : (
          <Text accessibilityRole="alert" style={{ color: colors.error }}>
            This collar no longer exists.
          </Text>
        )}
      </View>
    );
  }

  return (
    <ScrollView
      automaticallyAdjustKeyboardInsets
      keyboardShouldPersistTaps="handled"
      style={[shared.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={[
        shared.content,
        { paddingBottom: insets.bottom + 24 },
      ]}
    >
      <View style={styles.header}>
        <Text
          accessibilityRole="header"
          style={[shared.title, styles.name, { color: colors.text }]}
          testID="collar-name"
        >
          {device.name}
        </Text>
        <FavoriteButton device={device} />
      </View>
      <QuickActions device={device} />
      <View style={[shared.card, { backgroundColor: colors.card }]}>
        <Fact label="Hardware ID" value={device.hardware_id} />
        <Fact
          label="Battery"
          value={BATTERY_TIER_LABELS[device.battery_tier]}
        />
        <Fact
          label="Configuration version"
          value={String(device.config.config_version)}
        />
        <Fact
          label="Upload token"
          value={device.has_token ? 'Set' : 'Not set'}
        />
      </View>

      <LostPetSection device={device} />
      <TrackingModeSection device={device} />
      <IntervalsSection device={device} />
      <SharingSection device={device} />
      <TokenSection device={device} />

      {remove.isError ? (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          Could not delete the collar: {describeError(remove.error)}
        </Text>
      ) : null}
      <Button
        label="Delete Collar"
        variant="danger"
        busy={remove.isPending}
        onPress={confirmDelete}
        testID="delete-collar"
      />
    </ScrollView>
  );
}

function QuickActions({ device }: { device: Device }) {
  const { mapStore } = useServices();
  const colors = usePalette();
  const now = useNow();
  const { status } = useRing(device);
  const { id, name, ring_requested_at } = device;

  return (
    <View style={[shared.card, { backgroundColor: colors.card }]}>
      <View style={styles.actions}>
        <View style={styles.action}>
          <RingButton device={device} label="Ring collar" />
        </View>
        <View style={styles.action}>
          <Button
            label="View on map"
            accessibilityLabel={`View ${name} on the map`}
            variant="secondary"
            compact
            onPress={() => showPetOnMap(mapStore, id)}
            testID="collar-view-on-map"
          />
        </View>
        <View style={styles.action}>
          <Button
            label="History"
            variant="secondary"
            compact
            onPress={() => showPetHistory(mapStore, id)}
            testID="collar-history"
          />
        </View>
      </View>
      {status !== null ? (
        <Text
          accessibilityLiveRegion="polite"
          style={{ color: colors.text }}
          testID="ring-status"
        >
          {status}
        </Text>
      ) : ring_requested_at !== null ? (
        <Text style={{ color: colors.text }} testID="ring-status">
          Last ring requested {formatAgo(ring_requested_at, now)}
        </Text>
      ) : null}
      <Text style={[shared.small, { color: colors.muted }]}>
        Collars do not play a sound yet: the request is recorded until their
        firmware supports it.
      </Text>
    </View>
  );
}

function Fact({ label, value }: { label: string; value: string }) {
  const colors = usePalette();
  return (
    <View accessible style={styles.fact}>
      <Text style={{ color: colors.muted }}>{label}</Text>
      <Text selectable style={[styles.value, { color: colors.text }]}>
        {value}
      </Text>
    </View>
  );
}

function TrackingModeSection({ device }: { device: Device }) {
  const { api } = useServices();
  const queryClient = useQueryClient();
  const colors = usePalette();
  const change = useMutation({
    mutationFn: (trackingMode: TrackingMode) =>
      api.patchDeviceConfig(device.id, { tracking_mode: trackingMode }),
    // The same update as the live event, which may arrive first: the cache
    // keeps whichever `config_version` is newer.
    onSuccess: config =>
      applyWsEvent(queryClient, { type: 'config_updated', config }),
  });
  const mode = device.config.tracking_mode;

  return (
    <View style={[shared.card, { backgroundColor: colors.card }]}>
      <Text style={[shared.sectionTitle, { color: colors.muted }]}>
        Tracking mode
      </Text>
      <SegmentedControl
        label="Tracking mode"
        options={TRACKING_MODES}
        value={change.isPending ? change.variables : mode}
        onChange={next => {
          if (next !== mode) {
            change.mutate(next);
          }
        }}
        format={formatTrackingMode}
        testID="tracking-mode"
        disabled={change.isPending}
      />
      <Text style={[shared.small, { color: colors.muted }]}>
        Live reports most often and uses the most battery; Eco the least. The
        collar switches the next time it connects.
      </Text>
      {change.isError ? (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          Could not change the mode: {describeError(change.error)}
        </Text>
      ) : null}
    </View>
  );
}

function TokenSection({ device }: { device: Device }) {
  const { api } = useServices();
  const queryClient = useQueryClient();
  const colors = usePalette();
  const [token, setToken] = useState<string | null>(null);
  const rotate = useMutation({
    mutationFn: async () => {
      const { device_token } = await api.rotateDeviceToken(device.id);
      // Not returned: the mutation cache would keep the secret.
      setToken(device_token);
    },
    // `has_token` changes with a collar's first token.
    onSuccess: () => {
      queryClient.invalidateQueries({
        queryKey: queryKeys.devices,
        exact: true,
      });
    },
  });

  const confirmRotate = () =>
    Alert.alert(
      'Rotate the token?',
      `The current token stops working immediately. ${device.name}'s collar cannot send its location until it has the new one.`,
      [
        { text: 'Cancel', style: 'cancel' },
        {
          text: 'Rotate',
          style: 'destructive',
          onPress: () => rotate.mutate(),
        },
      ],
    );

  if (token !== null) {
    return <TokenReveal token={token} onDone={() => setToken(null)} />;
  }
  return (
    <>
      {rotate.isError ? (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          Could not rotate the token: {describeError(rotate.error)}
        </Text>
      ) : null}
      <Button
        label="Rotate Token"
        variant="secondary"
        busy={rotate.isPending}
        onPress={confirmRotate}
        testID="rotate-token"
      />
    </>
  );
}

const styles = StyleSheet.create({
  header: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  name: {
    flex: 1,
  },
  actions: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    gap: 8,
  },
  action: {
    flexGrow: 1,
  },
  fact: {
    flexDirection: 'row',
    justifyContent: 'space-between',
    gap: 12,
  },
  value: {
    flexShrink: 1,
    fontWeight: '600',
    textAlign: 'right',
  },
});
