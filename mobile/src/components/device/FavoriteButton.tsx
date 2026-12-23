import React from 'react';
import { Pressable, StyleSheet, Text } from 'react-native';

import type { Device } from '../../domain/types';
import { useFavorite } from '../../hooks/useFavorite';
import { usePalette } from '../../ui/theme';

/** The star that marks a pet as a favorite. */
export function FavoriteButton({ device }: { device: Device }) {
  const colors = usePalette();
  const toggle = useFavorite(device);
  const { id, name, is_favorite } = device;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={
        is_favorite ? `Remove ${name} from favorites` : `Favorite ${name}`
      }
      accessibilityState={{ selected: is_favorite }}
      onPress={toggle}
      style={({ pressed }) => [styles.button, { opacity: pressed ? 0.6 : 1 }]}
      testID={`favorite-${id}`}
    >
      <Text
        style={[
          styles.star,
          { color: is_favorite ? colors.warn : colors.muted },
        ]}
      >
        {is_favorite ? '★' : '☆'}
      </Text>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  button: {
    width: 44,
    height: 44,
    alignItems: 'center',
    justifyContent: 'center',
  },
  star: {
    fontSize: 26,
    lineHeight: 32,
  },
});
