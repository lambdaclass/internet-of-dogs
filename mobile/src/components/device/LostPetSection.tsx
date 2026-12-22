import React, { useState } from 'react';
import { Alert, StyleSheet, Text, View } from 'react-native';
import { useMutation, useQueryClient } from '@tanstack/react-query';

import { describeError } from '../../api/client';
import { applyWsEvent } from '../../api/wsCacheSync';
import {
  formatAgo,
  formatDateTime,
  formatRemaining,
  isDeviceLost,
} from '../../domain/format';
import {
  LOST_TTL_DEFAULT_HOURS,
  LOST_TTL_OPTIONS_HOURS,
} from '../../domain/limits';
import type { Device } from '../../domain/types';
import { useNow } from '../../hooks/useNow';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { SegmentedControl } from '../../ui/SegmentedControl';
import { shared, usePalette } from '../../ui/theme';

const formatHours = (hours: number) => `${hours} h`;

/**
 * Reporting the pet lost, which shows its exact location on the community
 * map (unless its sharing is private) and switches the collar to `live`,
 * until the report expires or the pet is marked as found.
 */
export function LostPetSection({ device }: { device: Device }) {
  const { api } = useServices();
  const queryClient = useQueryClient();
  const colors = usePalette();
  const now = useNow();
  const [ttlHours, setTtlHours] = useState<number>(LOST_TTL_DEFAULT_HOURS);

  const setDevice = (updated: Device) =>
    applyWsEvent(queryClient, { type: 'device_updated', device: updated });
  const report = useMutation({
    mutationFn: (ttl_hours: number) => api.markLost(device.id, { ttl_hours }),
    onSuccess: setDevice,
  });
  const found = useMutation({
    mutationFn: () => api.clearLost(device.id),
    onSuccess: setDevice,
  });

  const { name, lost_expires_at } = device;
  const lost = isDeviceLost(device, now);
  const isPrivate = device.map_visibility === 'private';

  const confirmReport = () => {
    const audience = isPrivate
      ? `${name}'s sharing is Private, so it will not appear on the community map, not even while reported lost.`
      : `For the next ${ttlHours} hours, other users will see ${name}'s exact location on the community map, so they can help find it.`;
    Alert.alert(
      `Report ${name} as lost?`,
      `${audience} Its collar switches to Live tracking. You can mark ${name} as found at any time.`,
      [
        { text: 'Cancel', style: 'cancel' },
        {
          text: 'Report Lost',
          style: 'destructive',
          onPress: () => {
            found.reset();
            report.mutate(ttlHours);
          },
        },
      ],
    );
  };

  return (
    <View
      style={[
        shared.card,
        { backgroundColor: colors.card },
        lost ? [styles.lost, { borderColor: colors.error }] : null,
      ]}
    >
      <Text style={[shared.sectionTitle, { color: colors.muted }]}>
        Lost pet
      </Text>
      {lost ? (
        <View accessible testID="lost-banner">
          <Text style={[styles.banner, { color: colors.error }]}>
            Reported lost
            {lost_expires_at === null
              ? ''
              : ` until ${formatDateTime(lost_expires_at).slice(0, 16)}`}
          </Text>
          <Text style={{ color: colors.text }}>
            {lost_expires_at === null
              ? ''
              : `Expires in ${formatRemaining(
                  Date.parse(lost_expires_at) - now,
                )}. `}
            {isPrivate
              ? 'Private: not shown on the community map.'
              : 'Its exact location is shown on the community map.'}
          </Text>
        </View>
      ) : (
        <>
          <Text style={{ color: colors.text }}>
            {device.is_lost
              ? `The lost report expired ${formatAgo(
                  lost_expires_at,
                  now,
                )}. Still missing? Report ${name} again.`
              : `Is ${name} missing? Report it lost so other users can help find it.`}
          </Text>
          <SegmentedControl
            label="Report lasts"
            options={LOST_TTL_OPTIONS_HOURS}
            value={ttlHours}
            onChange={setTtlHours}
            format={formatHours}
            testID="lost-ttl"
            disabled={report.isPending}
          />
          <Button
            label="Report Lost"
            variant="danger"
            busy={report.isPending}
            disabled={found.isPending}
            onPress={confirmReport}
            testID="report-lost"
          />
        </>
      )}
      {/* An expired report still keeps the collar in Live until it is cleared. */}
      {device.is_lost ? (
        <Button
          label="Mark as Found"
          variant={lost ? 'primary' : 'secondary'}
          busy={found.isPending}
          disabled={report.isPending}
          onPress={() => {
            report.reset();
            found.mutate();
          }}
          testID="mark-found"
        />
      ) : null}
      {report.isError || found.isError ? (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          {report.isError
            ? `Could not report ${name} as lost: `
            : `Could not mark ${name} as found: `}
          {describeError(report.error ?? found.error)}
        </Text>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  lost: {
    borderWidth: 2,
  },
  banner: {
    fontSize: 16,
    fontWeight: '700',
  },
});
