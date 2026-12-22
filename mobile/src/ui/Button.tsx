import React from 'react';
import { ActivityIndicator, Pressable, Text } from 'react-native';

import { shared, usePalette } from './theme';

export interface ButtonProps {
  label: string;
  onPress: () => void;
  /** `danger`: a destructive action. */
  variant?: 'primary' | 'secondary' | 'danger';
  disabled?: boolean;
  /** Shows a spinner (and disables the button). */
  busy?: boolean;
  testID?: string;
}

export function Button({
  label,
  onPress,
  variant = 'primary',
  disabled = false,
  busy = false,
  testID,
}: ButtonProps) {
  const colors = usePalette();
  const inactive = disabled || busy;
  const primary = variant === 'primary';
  const textColor = primary
    ? colors.onAccent
    : variant === 'danger'
    ? colors.error
    : colors.text;

  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      accessibilityState={{ disabled: inactive, busy }}
      disabled={inactive}
      onPress={onPress}
      testID={testID}
      style={({ pressed }) => [
        shared.button,
        primary
          ? { backgroundColor: colors.accent }
          : {
              backgroundColor: colors.card,
              borderColor: colors.border,
              borderWidth: 1,
            },
        { opacity: pressed || inactive ? 0.6 : 1 },
      ]}
    >
      {busy ? <ActivityIndicator color={textColor} /> : null}
      <Text style={[shared.buttonText, { color: textColor }]}>{label}</Text>
    </Pressable>
  );
}
