import React, { useState } from 'react';
import { StyleSheet, Text, TextInput, View } from 'react-native';
import { useMutation, useQueryClient } from '@tanstack/react-query';

import { describeError } from '../../api/client';
import { applyWsEvent } from '../../api/wsCacheSync';
import {
  formatIntervalBounds,
  INTERVAL_FIELDS,
  INTERVAL_LABELS,
  intervalChanges,
  intervalUnit,
  type IntervalDraft,
} from '../../domain/intervals';
import type { Device, DeviceConfigPatch } from '../../domain/types';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { shared, usePalette } from '../../ui/theme';

const NO_DRAFT: IntervalDraft = {};

/** How often the collar reports in each mode, and while the pet rests. */
export function IntervalsSection({ device }: { device: Device }) {
  const { api } = useServices();
  const queryClient = useQueryClient();
  const colors = usePalette();
  // Only what was edited: the other fields follow the collar's configuration,
  // which may change elsewhere in the meantime.
  const [written, setWritten] = useState<IntervalDraft>(NO_DRAFT);
  const save = useMutation({
    mutationFn: (patch: DeviceConfigPatch) =>
      api.patchDeviceConfig(device.id, patch),
    // The same update as the live event, which may arrive first: the cache
    // keeps whichever `config_version` is newer.
    onSuccess: config =>
      applyWsEvent(queryClient, { type: 'config_updated', config }),
  });
  // Once saved, it is the collar's configuration: it reaches this component
  // before the success does, so the old values are never shown in between.
  const draft = save.isSuccess ? NO_DRAFT : written;
  const changes = intervalChanges(device.config, draft);
  const wrong = changes.error === null ? [] : changes.fields;
  const nothingToSave =
    changes.patch === null || Object.keys(changes.patch).length === 0;
  const edit = (next: IntervalDraft) => {
    // It was about what the fields said before.
    save.reset();
    setWritten(next);
  };

  return (
    <View style={[shared.card, { backgroundColor: colors.card }]}>
      <Text style={[shared.sectionTitle, { color: colors.muted }]}>
        Reporting intervals
      </Text>
      {INTERVAL_FIELDS.map(field => {
        const unit = intervalUnit(field) === 'm' ? 'meters' : 'seconds';
        return (
          <View key={field} style={styles.row}>
            <View style={styles.label}>
              <Text style={[styles.name, { color: colors.text }]}>
                {INTERVAL_LABELS[field]}
              </Text>
              <Text style={[shared.small, { color: colors.muted }]}>
                {formatIntervalBounds(field)}
              </Text>
            </View>
            <TextInput
              accessibilityLabel={`${INTERVAL_LABELS[field]}, ${unit}`}
              editable={!save.isPending}
              keyboardType="number-pad"
              onChangeText={text => edit({ ...draft, [field]: text })}
              style={[
                shared.input,
                styles.input,
                {
                  color: colors.text,
                  borderColor: wrong.includes(field)
                    ? colors.error
                    : colors.border,
                  backgroundColor: colors.background,
                },
              ]}
              testID={`interval-${field}`}
              value={draft[field] ?? String(device.config[field])}
            />
          </View>
        );
      })}
      <Text style={[shared.small, { color: colors.muted }]}>
        Shorter intervals use more battery. In Normal mode, a pet that stays
        within the resting radius is reported less and less often, down to once
        every resting interval. The collar applies changes the next time it
        connects.
      </Text>
      {changes.error !== null ? (
        <Text
          accessibilityRole="alert"
          style={{ color: colors.error }}
          testID="intervals-error"
        >
          {changes.error}
        </Text>
      ) : save.isError ? (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          Could not save the intervals: {describeError(save.error)}
        </Text>
      ) : null}
      <View style={shared.cardActions}>
        <View style={shared.cardAction}>
          <Button
            label="Reset"
            accessibilityLabel="Reset the intervals to the saved ones"
            variant="secondary"
            compact
            disabled={Object.keys(draft).length === 0 || save.isPending}
            onPress={() => edit(NO_DRAFT)}
            testID="reset-intervals"
          />
        </View>
        <View style={shared.cardAction}>
          <Button
            label="Save intervals"
            compact
            busy={save.isPending}
            disabled={nothingToSave}
            onPress={() => {
              if (changes.patch !== null) {
                save.mutate(changes.patch);
              }
            }}
            testID="save-intervals"
          />
        </View>
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  row: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 12,
  },
  label: {
    flex: 1,
  },
  name: {
    fontSize: 16,
  },
  input: {
    width: 96,
    textAlign: 'right',
  },
});
