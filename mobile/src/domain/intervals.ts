/**
 * The reporting intervals of a collar as a person edits them: text to whole
 * numbers within the backend's rules (`Domain.DeviceConfig.validate/1`). Pure.
 */

import { DEVICE_CONFIG_BOUNDS } from './limits';
import type { DeviceConfig, DeviceConfigPatch } from './types';

export const INTERVAL_FIELDS = [
  'normal_interval_s',
  'live_interval_s',
  'eco_interval_s',
  'stationary_max_interval_s',
  'stationary_radius_m',
] as const;

export type IntervalField = (typeof INTERVAL_FIELDS)[number];

/** What was typed, only for the fields that were edited. */
export type IntervalDraft = Partial<Record<IntervalField, string>>;

export const INTERVAL_LABELS: Record<IntervalField, string> = {
  normal_interval_s: 'Normal interval',
  live_interval_s: 'Live interval',
  eco_interval_s: 'Eco interval',
  stationary_max_interval_s: 'Resting interval',
  stationary_radius_m: 'Resting radius',
};

export const intervalUnit = (field: IntervalField): 's' | 'm' =>
  field === 'stationary_radius_m' ? 'm' : 's';

/** `60–3600 s` */
export function formatIntervalBounds(field: IntervalField): string {
  const [min, max] = DEVICE_CONFIG_BOUNDS[field];
  return `${min}–${max} ${intervalUnit(field)}`;
}

/** Pairs that the backend wants in this order, or equal. */
const ORDER: readonly (readonly [
  lower: IntervalField,
  upper: IntervalField,
])[] = [
  ['live_interval_s', 'normal_interval_s'],
  ['normal_interval_s', 'eco_interval_s'],
  ['normal_interval_s', 'stationary_max_interval_s'],
];

export type IntervalChanges =
  /** An empty patch: nothing to save. */
  | { patch: DeviceConfigPatch; error: null }
  /** The first problem, and the fields it is about. */
  | { patch: null; error: string; fields: readonly IntervalField[] };

/** What saving `draft` would change in `config`, or why it cannot be saved. */
export function intervalChanges(
  config: DeviceConfig,
  draft: IntervalDraft,
): IntervalChanges {
  const next = { ...config };
  const patch: DeviceConfigPatch = {};
  for (const field of INTERVAL_FIELDS) {
    const text = draft[field]?.trim();
    if (text === undefined) {
      continue;
    }
    const [min, max] = DEVICE_CONFIG_BOUNDS[field];
    const value = /^\d+$/.test(text) ? Number(text) : NaN;
    if (!(value >= min && value <= max)) {
      return {
        patch: null,
        error: `${
          INTERVAL_LABELS[field]
        } must be a whole number, ${formatIntervalBounds(field)}.`,
        fields: [field],
      };
    }
    next[field] = value;
    if (value !== config[field]) {
      patch[field] = value;
    }
  }
  for (const [lower, upper] of ORDER) {
    if (next[lower] > next[upper]) {
      return {
        patch: null,
        error: `${
          INTERVAL_LABELS[lower]
        } must not be longer than the ${INTERVAL_LABELS[upper].toLowerCase()}.`,
        fields: [lower, upper],
      };
    }
  }
  return { patch, error: null };
}
