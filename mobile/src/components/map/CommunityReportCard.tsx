import React from 'react';
import { ScrollView, StyleSheet, Text, View } from 'react-native';

import { formatReportKind } from '../../domain/community';
import { formatAgo } from '../../domain/format';
import type { CommunityReport } from '../../domain/types';
import { useResolveCommunityReport } from '../../hooks/useCommunityReports';
import { Button } from '../../ui/Button';
import { shared, usePalette } from '../../ui/theme';

/** The report chosen on the community map. Its reporter can resolve it here. */
export function CommunityReportCard({
  report,
  now,
  onClose,
}: {
  report: CommunityReport;
  now: number;
  onClose: () => void;
}) {
  const colors = usePalette();
  const resolve = useResolveCommunityReport(report);
  const { kind, pet_name, description, contact_note, reporter_handle } = report;
  const reporter = report.is_mine
    ? 'Reported by you'
    : reporter_handle === null
    ? 'Reported'
    : `Reported by ${reporter_handle}`;

  return (
    <View
      style={[shared.card, { backgroundColor: colors.card }]}
      testID="report-card"
    >
      <ScrollView style={styles.texts} contentContainerStyle={styles.content}>
        <Text
          accessibilityRole="header"
          style={[styles.title, { color: colors.text }]}
        >
          {formatReportKind(kind)}
          {pet_name === null ? '' : `: ${pet_name}`}
        </Text>
        <Text style={[shared.small, { color: colors.muted }]}>
          {reporter} {formatAgo(report.created_at, now)}
        </Text>
        <Text style={{ color: colors.text }}>{description}</Text>
        {contact_note === null ? null : (
          <Text selectable style={{ color: colors.text }}>
            Contact: {contact_note}
          </Text>
        )}
      </ScrollView>
      <View style={styles.actions}>
        {report.is_mine ? (
          <View style={styles.action}>
            <Button
              label="Mark as resolved"
              compact
              busy={resolve.isPending}
              onPress={() => resolve.mutate()}
              testID="resolve-report"
            />
          </View>
        ) : null}
        <View style={styles.action}>
          <Button
            label="Close"
            accessibilityLabel="Close the report"
            variant="secondary"
            compact
            onPress={onClose}
            testID="close-report"
          />
        </View>
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  // A long description scrolls: the map above keeps its room.
  texts: {
    flexGrow: 0,
    maxHeight: 180,
  },
  content: {
    gap: 6,
  },
  title: {
    fontSize: 16,
    fontWeight: '700',
  },
  actions: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    gap: 8,
  },
  action: {
    flexGrow: 1,
    flexBasis: 120,
  },
});
