/**
 * The alerts inbox: every pet's alerts, newest first, or one pet's. An alert
 * can be acknowledged, and pressing it shows the pet on the map. New alerts
 * and acknowledgements made elsewhere arrive through the live WebSocket.
 */

import React, { useState } from 'react';
import {
  ActivityIndicator,
  FlatList,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from 'react-native';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { describeError } from '../../api/client';
import { queryKeys } from '../../api/queryKeys';
import { applyWsEvent } from '../../api/wsCacheSync';
import { ErrorState } from '../../components/common/ErrorState';
import { formatAlertType } from '../../domain/alerts';
import { formatAgo } from '../../domain/format';
import type { Alert, AlertType, Device, Uuid } from '../../domain/types';
import { useAlerts } from '../../hooks/useAlerts';
import { useIsOnline } from '../../hooks/useConnectivity';
import { useDevices } from '../../hooks/useDevices';
import { useNow } from '../../hooks/useNow';
import { showPetOnMap } from '../../navigation/navigationRef';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { shared, usePalette, type Palette } from '../../ui/theme';

const NO_DEVICES: Device[] = [];

function typeColor(type: AlertType, colors: Palette): string {
  switch (type) {
    case 'entered_safe_zone':
      return colors.ok;
    case 'low_battery':
      return colors.warn;
    default:
      return colors.error;
  }
}

export function AlertsScreen() {
  const { connectivity } = useServices();
  const online = useIsOnline();
  const queryClient = useQueryClient();
  const colors = usePalette();
  const insets = useSafeAreaInsets();
  const now = useNow();
  const devicesQuery = useDevices();
  const devices = devicesQuery.data?.devices ?? NO_DEVICES;
  const inbox = useAlerts();
  const [chosenId, setChosenId] = useState<Uuid | null>(null);
  const [refreshing, setRefreshing] = useState(false);

  // A filter on a pet that was deleted since would hide everything.
  const filterId = devices.some(({ id }) => id === chosenId) ? chosenId : null;
  const alerts =
    filterId === null
      ? inbox.alerts
      : inbox.alerts.filter(alert => alert.device_id === filterId);

  const refresh = async () => {
    setRefreshing(true);
    // Offline, refetching would only end once back online.
    if (online || (await connectivity.check())) {
      await Promise.all([
        devicesQuery.refetch(),
        ...devices.map(({ id }) =>
          queryClient.refetchQueries({ queryKey: queryKeys.alertsScope(id) }),
        ),
      ]);
    }
    setRefreshing(false);
  };

  const incomplete = devicesQuery.data === undefined || inbox.isPending;
  const loading =
    online &&
    (devicesQuery.isPending || (inbox.isPending && alerts.length === 0));
  const error =
    devicesQuery.data === undefined ? devicesQuery.error : inbox.error;
  const failed = error !== null || (!online && incomplete);

  return (
    <View
      style={[
        shared.screen,
        { backgroundColor: colors.background, paddingTop: insets.top },
      ]}
    >
      <View style={styles.header}>
        <Text
          accessibilityRole="header"
          style={[shared.title, { color: colors.text }]}
        >
          Alerts
        </Text>
        {inbox.unacknowledged > 0 ? (
          <Text style={{ color: colors.muted }}>
            {inbox.unacknowledged} not acknowledged
          </Text>
        ) : null}
      </View>

      {devices.length > 1 ? (
        <PetFilter
          devices={devices}
          selected={filterId}
          onSelect={setChosenId}
        />
      ) : null}

      {failed ? (
        <View style={styles.message}>
          <ErrorState
            title="Could not load your alerts"
            reason={describeError(error)}
            retrying={refreshing}
            onRetry={refresh}
            testID="alerts-error"
          />
        </View>
      ) : null}

      {loading ? (
        <ActivityIndicator
          accessibilityLabel="Loading your alerts"
          style={styles.message}
        />
      ) : (
        <FlatList
          data={alerts}
          keyExtractor={alert => alert.id}
          renderItem={({ item }) => (
            <AlertRow
              alert={item}
              petName={
                devices.find(({ id }) => id === item.device_id)?.name ?? ''
              }
              now={now}
            />
          )}
          contentContainerStyle={styles.list}
          ListEmptyComponent={
            failed ? undefined : (
              <Text style={{ color: colors.muted }} testID="alerts-empty">
                No alerts yet. You will see here when a pet leaves or enters a
                safe zone, and when a collar runs low on battery.
              </Text>
            )
          }
          onRefresh={refresh}
          refreshing={refreshing}
          testID="alerts-list"
        />
      )}
    </View>
  );
}

function PetFilter({
  devices,
  selected,
  onSelect,
}: {
  devices: readonly Device[];
  selected: Uuid | null;
  onSelect: (deviceId: Uuid | null) => void;
}) {
  const colors = usePalette();
  const options = [
    { id: null, name: 'All pets' },
    ...devices.map(({ id, name }) => ({ id, name })),
  ];
  return (
    <ScrollView
      horizontal
      accessibilityRole="radiogroup"
      accessibilityLabel="Pet"
      contentContainerStyle={styles.filters}
      showsHorizontalScrollIndicator={false}
      style={styles.filterBar}
    >
      {options.map(({ id, name }) => {
        const checked = id === selected;
        return (
          <Pressable
            key={id ?? 'all'}
            accessibilityRole="radio"
            accessibilityLabel={`Show alerts of: ${name}`}
            accessibilityState={{ checked }}
            onPress={() => onSelect(id)}
            style={[
              styles.filter,
              {
                backgroundColor: checked ? colors.accent : colors.card,
                borderColor: colors.border,
              },
            ]}
            testID={`pet-filter-${id ?? 'all'}`}
          >
            <Text style={{ color: checked ? colors.onAccent : colors.text }}>
              {name}
            </Text>
          </Pressable>
        );
      })}
    </ScrollView>
  );
}

function AlertRow({
  alert,
  petName,
  now,
}: {
  alert: Alert;
  petName: string;
  now: number;
}) {
  const { api, mapStore } = useServices();
  const queryClient = useQueryClient();
  const colors = usePalette();
  const acknowledge = useMutation({
    mutationFn: () => api.ackAlert(alert.device_id, alert.id),
    // The same update as the live event, which may arrive first.
    onSuccess: acknowledged =>
      applyWsEvent(queryClient, {
        type: 'alert_acknowledged',
        device_id: acknowledged.device_id,
        alert: acknowledged,
      }),
  });
  const color = typeColor(alert.alert_type, colors);
  const isNew = alert.acknowledged_at === null;

  // The button is next to the pressable text, not inside it: screen readers
  // cannot reach a button inside a button.
  return (
    <View
      style={[
        styles.row,
        {
          backgroundColor: colors.card,
          borderLeftColor: isNew ? color : colors.border,
        },
      ]}
      testID={`alert-${alert.id}`}
    >
      <Pressable
        accessibilityRole="button"
        accessibilityHint="Shows the pet on the map"
        onPress={() => showPetOnMap(mapStore, alert.device_id)}
        style={({ pressed }) => [styles.text, { opacity: pressed ? 0.6 : 1 }]}
      >
        <View style={styles.line}>
          <Text style={[styles.badge, { color, borderColor: color }]}>
            {formatAlertType(alert.alert_type)}
          </Text>
          <Text style={[shared.small, { color: colors.muted }]}>
            {formatAgo(alert.recorded_at, now)}
          </Text>
        </View>
        <Text style={[styles.pet, { color: colors.text }]}>{petName}</Text>
        <Text style={{ color: colors.text }}>{alert.message}</Text>
      </Pressable>
      {acknowledge.isError ? (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          Could not acknowledge the alert: {describeError(acknowledge.error)}
        </Text>
      ) : null}
      {isNew ? (
        <Button
          label="Acknowledge"
          variant="secondary"
          busy={acknowledge.isPending}
          onPress={() => acknowledge.mutate()}
          testID={`ack-${alert.id}`}
        />
      ) : (
        <Text
          style={[shared.small, { color: colors.muted }]}
          testID={`acked-${alert.id}`}
        >
          Acknowledged {formatAgo(alert.acknowledged_at, now)}
        </Text>
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  header: {
    paddingHorizontal: 16,
    paddingTop: 16,
    paddingBottom: 8,
  },
  filterBar: {
    flexGrow: 0,
  },
  filters: {
    paddingHorizontal: 16,
    paddingVertical: 8,
    gap: 8,
  },
  filter: {
    minHeight: 40,
    justifyContent: 'center',
    borderRadius: 20,
    borderWidth: 1,
    paddingHorizontal: 14,
  },
  message: {
    padding: 16,
  },
  list: {
    padding: 16,
    gap: 12,
  },
  row: {
    borderRadius: 12,
    borderLeftWidth: 4,
    padding: 14,
    gap: 10,
  },
  text: {
    gap: 4,
  },
  line: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    gap: 8,
  },
  badge: {
    fontSize: 12,
    fontWeight: '700',
    borderWidth: 1,
    borderRadius: 6,
    paddingHorizontal: 6,
    paddingVertical: 1,
    overflow: 'hidden',
  },
  pet: {
    fontSize: 16,
    fontWeight: '600',
  },
});
