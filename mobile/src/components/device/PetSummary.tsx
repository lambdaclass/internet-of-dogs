import React from 'react';
import { StyleSheet, Text, View } from 'react-native';

import {
  batteryLevel,
  formatAgo,
  formatBatteryStatus,
  formatTrackingMode,
  isDeviceLost,
  isDeviceOnline,
} from '../../domain/format';
import type { Device } from '../../domain/types';
import type { LatestFix } from '../../hooks/useDevices';
import { shared, usePalette } from '../../ui/theme';

export interface PetSummaryProps {
  device: Device;
  fix: LatestFix | undefined;
  now: number;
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

/** What a pet's card says: its name, status, tracking mode, battery and last fix. */
export function PetSummary({ device, fix, now }: PetSummaryProps) {
  const colors = usePalette();
  const point = fix?.point;
  const online = isDeviceOnline(point?.recorded_at, device.config, now);
  const { battery_tier } = device;
  const batteryColor = {
    normal: colors.muted,
    low: colors.warn,
    critical: colors.error,
  }[batteryLevel(point?.battery_pct, battery_tier)];

  return (
    <>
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
      <Text style={{ color: batteryColor }}>
        {formatBatteryStatus(point?.battery_pct, battery_tier)}
      </Text>
      <Text style={[shared.small, { color: colors.muted }]}>
        {describeLastFix(fix, now)}
      </Text>
    </>
  );
}

const styles = StyleSheet.create({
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
