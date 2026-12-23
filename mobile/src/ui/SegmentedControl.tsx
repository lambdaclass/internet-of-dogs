import React from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';

import { usePalette } from './theme';

export interface SegmentedControlProps<T extends string | number> {
  /** What is being chosen, for screen readers; prefixes each option's label. */
  label: string;
  options: readonly T[];
  /** `null`: none yet. */
  value: T | null;
  onChange: (value: T) => void;
  /** The text of an option; defaults to the option itself. */
  format?: (value: T) => string;
  disabled?: boolean;
  /** Each option's is `<testID>-<option>`. */
  testID?: string;
}

/** A row of mutually exclusive options. */
export function SegmentedControl<T extends string | number>({
  label,
  options,
  value,
  onChange,
  format = String,
  disabled = false,
  testID,
}: SegmentedControlProps<T>) {
  const colors = usePalette();
  return (
    <View
      accessibilityRole="radiogroup"
      accessibilityLabel={label}
      style={[styles.group, { borderColor: colors.border }]}
    >
      {options.map(option => {
        const selected = option === value;
        const text = format(option);
        return (
          <Pressable
            key={option}
            accessibilityRole="radio"
            accessibilityLabel={`${label}: ${text}`}
            accessibilityState={{ checked: selected, disabled }}
            disabled={disabled}
            onPress={() => onChange(option)}
            style={({ pressed }) => [
              styles.option,
              selected ? { backgroundColor: colors.accent } : null,
              { opacity: pressed || disabled ? 0.6 : 1 },
            ]}
            testID={testID === undefined ? undefined : `${testID}-${option}`}
          >
            <Text
              style={[
                styles.text,
                { color: selected ? colors.onAccent : colors.text },
              ]}
            >
              {text}
            </Text>
          </Pressable>
        );
      })}
    </View>
  );
}

const styles = StyleSheet.create({
  group: {
    flexDirection: 'row',
    borderWidth: 1,
    borderRadius: 10,
    overflow: 'hidden',
  },
  option: {
    flex: 1,
    minWidth: 44,
    minHeight: 40,
    paddingHorizontal: 10,
    alignItems: 'center',
    justifyContent: 'center',
  },
  text: {
    fontSize: 14,
    fontWeight: '600',
  },
});
