/** Colors and shared styles of the M0/M1 screens (light and dark). */

import { Platform, StyleSheet, useColorScheme } from 'react-native';

export interface Palette {
  background: string;
  card: string;
  border: string;
  text: string;
  muted: string;
  accent: string;
  onAccent: string;
  ok: string;
  warn: string;
  error: string;
}

export const lightColors: Palette = {
  background: '#f4f5f7',
  card: '#ffffff',
  border: '#d6d9de',
  text: '#16181d',
  muted: '#5c6370',
  accent: '#2563eb',
  onAccent: '#ffffff',
  ok: '#1b7f3b',
  warn: '#9a6700',
  error: '#b42318',
};

export const darkColors: Palette = {
  background: '#101215',
  card: '#1b1e24',
  border: '#343944',
  text: '#f1f3f5',
  muted: '#9aa3ad',
  accent: '#3b82f6',
  onAccent: '#ffffff',
  ok: '#4ade80',
  warn: '#facc15',
  error: '#f87171',
};

export function usePalette(): Palette {
  return useColorScheme() === 'dark' ? darkColors : lightColors;
}

export const shared = StyleSheet.create({
  screen: {
    flex: 1,
  },
  content: {
    padding: 24,
    gap: 16,
  },
  title: {
    fontSize: 28,
    fontWeight: '700',
  },
  subtitle: {
    fontSize: 15,
    marginTop: -8,
  },
  sectionTitle: {
    fontSize: 13,
    fontWeight: '600',
    textTransform: 'uppercase',
    letterSpacing: 0.5,
  },
  card: {
    borderRadius: 12,
    padding: 16,
    gap: 12,
  },
  button: {
    borderRadius: 10,
    paddingVertical: 14,
    paddingHorizontal: 16,
    alignItems: 'center',
    justifyContent: 'center',
    flexDirection: 'row',
    gap: 8,
  },
  buttonText: {
    fontSize: 16,
    fontWeight: '600',
  },
  input: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 8,
    paddingHorizontal: 12,
    paddingVertical: 10,
    fontSize: 16,
  },
  mono: {
    fontFamily: Platform.select({ ios: 'Menlo', default: 'monospace' }),
  },
  small: {
    fontSize: 12,
  },
  /** The buttons of a card, side by side while they fit. */
  cardActions: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    gap: 8,
  },
  cardAction: {
    flexGrow: 1,
    flexBasis: 120,
  },
  /** Floats in the corner of a map. */
  mapButton: {
    position: 'absolute',
    right: 12,
    bottom: 12,
    minHeight: 44,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    borderRadius: 22,
    borderWidth: 1,
    paddingHorizontal: 16,
  },
  mapButtonText: {
    fontSize: 14,
    fontWeight: '600',
  },
  /** A count or short status in a filled pill. */
  badge: {
    minWidth: 18,
    borderRadius: 9,
    paddingHorizontal: 5,
    fontSize: 11,
    lineHeight: 18,
    fontWeight: '700',
    textAlign: 'center',
    overflow: 'hidden',
  },
});
