import React from 'react';
import { Pressable, StyleSheet, Text } from 'react-native';

import { usePalette } from '../../ui/theme';

/** An on/off button floating in the map's corner. */
export function MapToggle({
  text,
  accessibilityLabel,
  checked,
  onChange,
  testID,
}: {
  text: string;
  accessibilityLabel: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  testID?: string;
}) {
  const colors = usePalette();
  return (
    <Pressable
      accessibilityRole="switch"
      accessibilityLabel={accessibilityLabel}
      accessibilityState={{ checked }}
      onPress={() => onChange(!checked)}
      style={[
        styles.toggle,
        {
          backgroundColor: checked ? colors.accent : colors.card,
          borderColor: colors.border,
        },
      ]}
      testID={testID}
    >
      <Text
        style={[
          styles.text,
          { color: checked ? colors.onAccent : colors.text },
        ]}
      >
        {text}
      </Text>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  toggle: {
    position: 'absolute',
    right: 12,
    bottom: 12,
    minHeight: 44,
    justifyContent: 'center',
    borderRadius: 22,
    borderWidth: 1,
    paddingHorizontal: 16,
  },
  text: {
    fontSize: 14,
    fontWeight: '600',
  },
});
