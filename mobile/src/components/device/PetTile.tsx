import React from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { useNavigation } from '@react-navigation/native';

import { isDeviceLost } from '../../domain/format';
import { useRing } from '../../hooks/useRing';
import { showPetOnMap } from '../../navigation/navigationRef';
import type { RootNavigation } from '../../navigation/types';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { shared, usePalette } from '../../ui/theme';
import { FavoriteButton } from './FavoriteButton';
import { LostButton } from './LostButton';
import { PetSummary, type PetSummaryProps } from './PetSummary';
import { RingButton } from './RingButton';

/** One pet on the Pets screen: opens its details, with quick actions below. */
export function PetTile({ device, fix, now }: PetSummaryProps) {
  const { mapStore } = useServices();
  const navigation = useNavigation<RootNavigation>();
  const colors = usePalette();
  const { status } = useRing(device);
  const lost = isDeviceLost(device, now);

  return (
    <View
      style={[
        styles.tile,
        {
          backgroundColor: colors.card,
          borderColor: lost ? colors.error : colors.border,
        },
      ]}
    >
      <View style={styles.header}>
        <Pressable
          accessibilityRole="button"
          accessibilityHint="Opens its details"
          onPress={() =>
            navigation.navigate('DeviceDetail', { deviceId: device.id })
          }
          style={({ pressed }) => [
            styles.summary,
            { opacity: pressed ? 0.6 : 1 },
          ]}
          testID={`pet-tile-${device.id}`}
        >
          <PetSummary device={device} fix={fix} now={now} />
        </Pressable>
        <FavoriteButton device={device} />
      </View>
      <View style={styles.actions}>
        <View style={styles.action}>
          <RingButton device={device} />
        </View>
        <View style={styles.action}>
          <Button
            label="View on map"
            accessibilityLabel={`View ${device.name} on the map`}
            variant="secondary"
            compact
            onPress={() => showPetOnMap(mapStore, device.id)}
            testID={`view-on-map-${device.id}`}
          />
        </View>
        <View style={styles.action}>
          <LostButton device={device} now={now} />
        </View>
      </View>
      {status === null ? null : (
        <Text
          accessibilityLiveRegion="polite"
          style={[shared.small, { color: colors.muted }]}
        >
          {status}. Collars do not play a sound yet.
        </Text>
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  tile: {
    // One column on a phone, more where they fit.
    flexGrow: 1,
    flexShrink: 1,
    flexBasis: 300,
    borderRadius: 16,
    borderWidth: 1,
    padding: 14,
    gap: 12,
  },
  header: {
    flexDirection: 'row',
    alignItems: 'flex-start',
    gap: 8,
  },
  summary: {
    flex: 1,
    gap: 2,
  },
  // Two in a row on a phone, with the third below them; three where they fit.
  actions: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    gap: 8,
  },
  action: {
    flexGrow: 1,
    flexShrink: 1,
    flexBasis: 120,
  },
});
