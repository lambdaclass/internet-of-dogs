import React from 'react';
import { Pressable, Text } from 'react-native';

import { shared, usePalette } from '../../ui/theme';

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
        shared.mapButton,
        {
          backgroundColor: checked ? colors.accent : colors.card,
          borderColor: colors.border,
        },
      ]}
      testID={testID}
    >
      <Text
        style={[
          shared.mapButtonText,
          { color: checked ? colors.onAccent : colors.text },
        ]}
      >
        {text}
      </Text>
    </Pressable>
  );
}
