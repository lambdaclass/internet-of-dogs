import React from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';

import {
  formatAgo,
  formatBattery,
  formatTrackingMode,
  isDeviceLost,
  isDeviceOnline,
  isLowBattery,
} from '../../domain/format';
import type { Device, Uuid } from '../../domain/types';
import type { LatestFix } from '../../hooks/useDevices';
import { shared, usePalette } from '../../ui/theme';

export interface PetCardProps {
  device: Device;
  fix: LatestFix | undefined;
  now: number;
  selected: boolean;
  onSelect: (deviceId: Uuid) => void;
}

function describeLastFix(fix: LatestFix | undefined, now: number): string {
  if (fix?.failed) {
    return 'Last fix unavailable';
  }
  if (fix?.point === undefined) {
    return 'Loading…';
  }
  return fix.point === null
    ? 'No fix yet'
    : `Last fix ${formatAgo(fix.point.recorded_at, now)}`;
}

/** One pet in the map's selector strip. */
export function PetCard({
  device,
  fix,
  now,
  selected,
  onSelect,
}: PetCardProps) {
  const colors = usePalette();
  const point = fix?.point;
  const online = isDeviceOnline(point?.recorded_at, device.config, now);
  const lowBattery = isLowBattery(point?.battery_pct, device.battery_tier);

  return (
    <Pressable
      accessibilityRole="button"
      accessibilityState={{ selected }}
      onPress={() => onSelect(device.id)}
      style={[
        styles.card,
        {
          backgroundColor: colors.card,
          borderColor: selected ? colors.accent : colors.border,
        },
      ]}
      testID={`pet-card-${device.id}`}
    >
      <View style={styles.row}>
        <Text numberOfLines={1} style={[styles.name, { color: colors.text }]}>
          {device.name}
        </Text>
        {isDeviceLost(device, now) ? (
          <Text style={[styles.lost, { color: colors.error }]}>LOST</Text>
        ) : null}
      </View>
      <Text style={{ color: colors.text }}>
        {point ? (
          <Text style={{ color: online ? colors.ok : colors.muted }}>
            {online ? 'Online · ' : 'Offline · '}
          </Text>
        ) : null}
        {formatTrackingMode(device.config.tracking_mode)}
      </Text>
      <Text style={{ color: lowBattery ? colors.warn : colors.muted }}>
        {lowBattery ? 'Low battery' : 'Battery'}{' '}
        {formatBattery(point?.battery_pct)}
      </Text>
      <Text style={[shared.small, { color: colors.muted }]}>
        {describeLastFix(fix, now)}
      </Text>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  card: {
    width: 170,
    borderRadius: 12,
    borderWidth: 2,
    padding: 12,
    gap: 2,
  },
  row: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 6,
  },
  name: {
    flex: 1,
    fontSize: 16,
    fontWeight: '600',
  },
  lost: {
    fontWeight: '700',
  },
});
