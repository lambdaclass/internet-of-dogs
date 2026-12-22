import React from 'react';
import { StyleSheet, Switch, Text, View } from 'react-native';
import { useMutation, useQueryClient } from '@tanstack/react-query';

import { describeError } from '../../api/client';
import { applyWsEvent } from '../../api/wsCacheSync';
import { formatMapVisibility } from '../../domain/format';
import type { Device, MapVisibility, SharingPatch } from '../../domain/types';
import { useServices } from '../../services';
import { SegmentedControl } from '../../ui/SegmentedControl';
import { shared, usePalette } from '../../ui/theme';

const VISIBILITIES: readonly MapVisibility[] = [
  'private',
  'lost_only',
  'community',
];

/** What other owners see with these settings (`Domain.Community`). */
function describeSharing(
  name: string,
  { map_visibility, approximate_location }: Required<SharingPatch>,
): string {
  switch (map_visibility) {
    case 'private':
      return `Only you can see ${name}. It never appears on the community map, not even when reported lost.`;
    case 'lost_only':
      return `Hidden from other users unless you report ${name} lost; then its exact location is shared until it is found or the report expires.`;
    case 'community':
      return approximate_location
        ? 'Other users see an area of about 150 m around the pet. Its exact location is shared only while it is reported lost.'
        : `Other users always see ${name}'s exact location, including at home.`;
  }
}

/** Who sees the pet on the community map, and how precisely. */
export function SharingSection({ device }: { device: Device }) {
  const { api } = useServices();
  const queryClient = useQueryClient();
  const colors = usePalette();
  const change = useMutation({
    mutationFn: (patch: SharingPatch) => api.patchSharing(device.id, patch),
    onSuccess: updated =>
      applyWsEvent(queryClient, { type: 'device_updated', device: updated }),
  });
  // While a change is on its way, show it.
  const sharing = {
    map_visibility: device.map_visibility,
    approximate_location: device.approximate_location,
    ...(change.isPending ? change.variables : null),
  };
  // Only `community` pets that are not lost are ever shown approximately.
  const canBlur = sharing.map_visibility === 'community';

  return (
    <View style={[shared.card, { backgroundColor: colors.card }]}>
      <Text style={[shared.sectionTitle, { color: colors.muted }]}>
        Community map
      </Text>
      <SegmentedControl
        label="Visibility"
        options={VISIBILITIES}
        value={sharing.map_visibility}
        onChange={next => {
          if (next !== device.map_visibility) {
            change.mutate({ map_visibility: next });
          }
        }}
        format={formatMapVisibility}
        testID="visibility"
        disabled={change.isPending}
      />
      <View style={styles.row}>
        <Text
          style={[
            styles.label,
            { color: canBlur ? colors.text : colors.muted },
          ]}
        >
          Approximate location
        </Text>
        <Switch
          accessibilityLabel="Approximate location"
          disabled={!canBlur || change.isPending}
          onValueChange={next => change.mutate({ approximate_location: next })}
          value={sharing.approximate_location}
        />
      </View>
      <Text style={[shared.small, { color: colors.muted }]}>
        {describeSharing(device.name, sharing)}
      </Text>
      {change.isError ? (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          Could not change the sharing: {describeError(change.error)}
        </Text>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  row: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 12,
  },
  label: {
    flex: 1,
    fontSize: 16,
  },
});
