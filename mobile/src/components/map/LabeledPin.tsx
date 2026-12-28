import React from 'react';
import { StyleSheet, Text, View } from 'react-native';

import { usePalette } from '../../ui/theme';

/** Where a `LabeledPin` touches the map: the `anchor` of its `<Marker>`. */
export const PIN_TIP = { x: 0.5, y: 1 };

/**
 * A map pin with a label above it: a round one, or a square one around a
 * `symbol`, so that two kinds of pins differ in more than their color.
 */
export function LabeledPin({
  label,
  color,
  labelColor,
  symbol,
}: {
  label: string;
  /** Readable on both Apple's and Google's map, light or dark. */
  color: string;
  labelColor: string;
  symbol?: string;
}) {
  const colors = usePalette();
  return (
    // Not collapsed: on iOS the marker is as big as its only child, and without
    // this view that would be the label alone, so the pin could not be pressed.
    <View collapsable={false} style={styles.pin}>
      <Text
        numberOfLines={1}
        style={[
          styles.label,
          {
            color: labelColor,
            backgroundColor: colors.card,
            borderColor: color,
          },
        ]}
      >
        {label}
      </Text>
      <View
        style={[
          styles.head,
          symbol === undefined ? null : styles.square,
          { backgroundColor: color },
        ]}
      >
        {symbol === undefined ? null : (
          <Text style={styles.symbol}>{symbol}</Text>
        )}
      </View>
      <View style={[styles.tip, { borderTopColor: color }]} />
    </View>
  );
}

const styles = StyleSheet.create({
  // Fixed width, so the tip stays on the position whatever the label.
  pin: {
    width: 140,
    alignItems: 'center',
  },
  label: {
    maxWidth: 140,
    marginBottom: 2,
    fontSize: 11,
    fontWeight: '700',
    borderWidth: 1,
    borderRadius: 6,
    paddingHorizontal: 5,
    paddingVertical: 1,
    overflow: 'hidden',
  },
  head: {
    width: 22,
    height: 22,
    borderRadius: 11,
    borderWidth: 3,
    borderColor: '#ffffff',
  },
  square: {
    width: 28,
    height: 28,
    borderRadius: 6,
    borderWidth: 2,
    alignItems: 'center',
    justifyContent: 'center',
  },
  symbol: {
    color: '#ffffff',
    fontSize: 16,
    lineHeight: 20,
    fontWeight: '800',
  },
  tip: {
    width: 0,
    height: 0,
    marginTop: -2,
    borderLeftWidth: 5,
    borderRightWidth: 5,
    borderTopWidth: 8,
    borderLeftColor: 'transparent',
    borderRightColor: 'transparent',
  },
});
