import React from 'react';
import { ActivityIndicator, Pressable, StyleSheet, Text } from 'react-native';

import { shared, usePalette } from '../../ui/theme';

/** Floats over the map, above its `MapToggle`. */
export function CenterOnMeButton({
  locating,
  onPress,
}: {
  locating: boolean;
  onPress: () => void;
}) {
  const colors = usePalette();
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel="Center on me"
      accessibilityState={{ disabled: locating, busy: locating }}
      disabled={locating}
      onPress={onPress}
      style={[
        shared.mapButton,
        styles.button,
        { backgroundColor: colors.card, borderColor: colors.border },
      ]}
      testID="center-on-me"
    >
      {locating ? <ActivityIndicator color={colors.text} /> : null}
      <Text style={[shared.mapButtonText, { color: colors.text }]}>
        Center on me
      </Text>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  button: {
    bottom: 64,
  },
});
