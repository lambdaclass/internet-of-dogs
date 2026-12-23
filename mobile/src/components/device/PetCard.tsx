import React from 'react';
import { Pressable, StyleSheet, View } from 'react-native';

import type { Uuid } from '../../domain/types';
import { usePalette } from '../../ui/theme';
import { FavoriteButton } from './FavoriteButton';
import { LostButton } from './LostButton';
import { PetSummary, type PetSummaryProps } from './PetSummary';
import { RingButton } from './RingButton';

export interface PetCardProps extends PetSummaryProps {
  selected: boolean;
  onSelect: (deviceId: Uuid) => void;
}

/** One pet in the map's selector strip; the selected one has quick actions. */
export function PetCard({
  device,
  fix,
  now,
  selected,
  onSelect,
}: PetCardProps) {
  const colors = usePalette();
  return (
    <View
      style={[
        styles.card,
        {
          backgroundColor: colors.card,
          borderColor: selected ? colors.accent : colors.border,
        },
      ]}
    >
      {/* Not around the actions: screen readers cannot reach a button in a button. */}
      <Pressable
        accessibilityRole="button"
        accessibilityState={{ selected }}
        onPress={() => onSelect(device.id)}
        style={styles.summary}
        testID={`pet-card-${device.id}`}
      >
        <PetSummary device={device} fix={fix} now={now} />
      </Pressable>
      {selected ? (
        <View style={styles.actions}>
          <View style={styles.row}>
            <View style={styles.ring}>
              <RingButton device={device} />
            </View>
            <FavoriteButton device={device} />
          </View>
          <LostButton device={device} now={now} />
        </View>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  card: {
    width: 200,
    borderRadius: 12,
    borderWidth: 2,
  },
  summary: {
    padding: 12,
    gap: 2,
  },
  // The lost button has its own row: the card is too narrow for three.
  actions: {
    gap: 4,
    paddingHorizontal: 10,
    paddingBottom: 8,
  },
  row: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 4,
  },
  ring: {
    flex: 1,
  },
});
