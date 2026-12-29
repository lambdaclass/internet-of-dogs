import React from 'react';
import { Platform, StyleSheet, Text, View } from 'react-native';

import { usePalette } from '../../ui/theme';

/**
 * Where a `LabeledPin` touches the map: the `anchor` of its `<Marker>`, for
 * Google's map. Apple's ignores it: see `pinCenterOffset`.
 */
export const PIN_TIP = { x: 0.5, y: 1 };

/** Round, or square around a symbol. */
export type PinShape = 'round' | 'square';

/**
 * How high a pin is on iOS: the label (20, with its margin), the head (22 or
 * 28) and what the tip adds below it (6).
 */
const PIN_HEIGHT: Record<PinShape, number> = { round: 48, square: 54 };

const CENTER_OFFSET = {
  round: { x: 0, y: -PIN_HEIGHT.round / 2 },
  square: { x: 0, y: -PIN_HEIGHT.square / 2 },
};

/**
 * The `centerOffset` of the `<Marker>` of a `LabeledPin`. Apple's map puts the
 * middle of the view on the coordinate: half its height up, the tip is there.
 */
export const pinCenterOffset = (shape: PinShape) =>
  Platform.OS === 'ios' ? CENTER_OFFSET[shape] : undefined;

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
  const shape: PinShape = symbol === undefined ? 'round' : 'square';
  return (
    // Not collapsed: on iOS the marker is as big as its only child, and without
    // this view that would be the label alone, so the pin could not be pressed.
    <View
      collapsable={false}
      style={[
        styles.pin,
        // Known before it is laid out, for `pinCenterOffset`. A larger text
        // size makes the label grow above it, and the tip stays at the bottom.
        Platform.OS === 'ios' ? { height: PIN_HEIGHT[shape] } : null,
      ]}
    >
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
          shape === 'square' ? styles.square : null,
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
    justifyContent: 'flex-end',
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
