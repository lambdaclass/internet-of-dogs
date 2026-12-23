import React from 'react';
import { ActivityIndicator, Pressable, StyleSheet, Text } from 'react-native';

import { shared, usePalette } from './theme';

export interface ButtonBadge {
  /** `2 online` */
  text: string;
  /** In the color of an error. */
  urgent?: boolean;
}

export interface ButtonProps {
  label: string;
  /** For screen readers, when the label says too little on its own. */
  accessibilityLabel?: string;
  onPress: () => void;
  /** `danger`: a destructive action. */
  variant?: 'primary' | 'secondary' | 'danger';
  /** Smaller, for the actions of a card. */
  compact?: boolean;
  /** A short status after the label. */
  badge?: ButtonBadge;
  disabled?: boolean;
  /** Shows a spinner (and disables the button). */
  busy?: boolean;
  testID?: string;
}

export function Button({
  label,
  accessibilityLabel,
  onPress,
  variant = 'primary',
  compact = false,
  badge,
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
      accessibilityLabel={
        accessibilityLabel ?? (badge ? `${label}, ${badge.text}` : label)
      }
      accessibilityState={{ disabled: inactive, busy }}
      disabled={inactive}
      onPress={onPress}
      testID={testID}
      style={({ pressed }) => [
        shared.button,
        compact ? styles.compact : null,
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
      <Text
        style={[
          shared.buttonText,
          compact ? styles.compactText : null,
          { color: textColor },
        ]}
      >
        {label}
      </Text>
      {badge ? (
        <Text
          style={[
            shared.badge,
            {
              color: colors.card,
              backgroundColor: badge.urgent ? colors.error : colors.ok,
            },
          ]}
        >
          {badge.text}
        </Text>
      ) : null}
    </Pressable>
  );
}

const styles = StyleSheet.create({
  compact: {
    minHeight: 44,
    paddingVertical: 8,
    paddingHorizontal: 10,
  },
  compactText: {
    fontSize: 14,
  },
});
