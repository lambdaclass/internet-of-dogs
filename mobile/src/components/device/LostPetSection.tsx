import React, { useState } from 'react';
import { StyleSheet, Text, View } from 'react-native';

import {
  formatAgo,
  formatDateTime,
  formatRemaining,
} from '../../domain/format';
import {
  LOST_TTL_DEFAULT_HOURS,
  LOST_TTL_OPTIONS_HOURS,
} from '../../domain/limits';
import type { Device } from '../../domain/types';
import { useLostPet } from '../../hooks/useLostPet';
import { useNow } from '../../hooks/useNow';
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
  const colors = usePalette();
  const now = useNow();
  const [ttlHours, setTtlHours] = useState<number>(LOST_TTL_DEFAULT_HOURS);

  const { name, lost_expires_at } = device;
  const {
    isLost: lost,
    pending,
    reporting,
    error,
    confirmReportLost,
    markFound,
  } = useLostPet(device, now, { inlineErrors: true });
  const clearing = pending && !reporting;
  const isPrivate = device.map_visibility === 'private';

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
            disabled={reporting}
          />
          <Button
            label="Report Lost"
            variant="danger"
            busy={reporting}
            disabled={clearing}
            onPress={() => confirmReportLost(ttlHours)}
            testID="report-lost"
          />
        </>
      )}
      {/* An expired report still keeps the collar in Live until it is cleared. */}
      {device.is_lost ? (
        <Button
          label="Mark as Found"
          variant={lost ? 'primary' : 'secondary'}
          busy={clearing}
          disabled={reporting}
          onPress={markFound}
          testID="mark-found"
        />
      ) : null}
      {error === null ? null : (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          {error}
        </Text>
      )}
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
