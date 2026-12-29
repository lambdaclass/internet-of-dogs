import React from 'react';
import {
  ActivityIndicator,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from 'react-native';

import { formatReportKind, type LinkCandidate } from '../../domain/community';
import { formatDistance } from '../../domain/format';
import type { CommunityReportKind, Uuid } from '../../domain/types';
import { usePalette } from '../../ui/theme';

/** Chooses the report that may be of the same dog. */
export function LinkPicker({
  kind,
  candidates,
  failed,
  value,
  onChange,
  disabled,
}: {
  /** Of the reports to choose from. */
  kind: CommunityReportKind;
  /** The nearest one first; `undefined` until they load. */
  candidates: readonly LinkCandidate[] | undefined;
  /** They could not be loaded. */
  failed: boolean;
  value: Uuid | null;
  onChange: (reportId: Uuid) => void;
  disabled: boolean;
}) {
  const colors = usePalette();
  if (candidates === undefined) {
    return failed ? (
      <Text accessibilityRole="alert" style={{ color: colors.error }}>
        Could not load the {kind} reports.
      </Text>
    ) : (
      <ActivityIndicator accessibilityLabel={`Loading the ${kind} reports`} />
    );
  }
  if (candidates.length === 0) {
    return (
      <Text style={{ color: colors.text }}>There are no {kind} reports</Text>
    );
  }
  return (
    // It scrolls by itself: the message below stays within reach.
    <ScrollView
      keyboardShouldPersistTaps="handled"
      nestedScrollEnabled
      style={[styles.list, { borderColor: colors.border }]}
      testID="link-candidates"
    >
      <View
        accessibilityLabel={`Matching ${kind} report`}
        accessibilityRole="radiogroup"
      >
        {candidates.map(({ report, distanceM }) => {
          const selected = report.id === value;
          const title = report.pet_name ?? formatReportKind(report.kind);
          return (
            <Pressable
              key={report.id}
              accessibilityRole="radio"
              accessibilityState={{ checked: selected, disabled }}
              disabled={disabled}
              onPress={() => onChange(report.id)}
              style={({ pressed }) => [
                styles.option,
                selected ? { backgroundColor: colors.accent } : null,
                { opacity: pressed || disabled ? 0.6 : 1 },
              ]}
              testID={`link-${report.id}`}
            >
              <Text style={{ color: selected ? colors.onAccent : colors.text }}>
                {`${title} · ${formatDistance(distanceM)} away`}
              </Text>
            </Pressable>
          );
        })}
      </View>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  // Three and a half options, to show that there are more.
  list: {
    flexGrow: 0,
    maxHeight: 154,
    borderWidth: 1,
    borderRadius: 10,
  },
  option: {
    minHeight: 44,
    paddingHorizontal: 12,
    justifyContent: 'center',
  },
});
