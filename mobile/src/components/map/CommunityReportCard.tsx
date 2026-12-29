import React from 'react';
import {
  ActivityIndicator,
  Alert,
  Image,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from 'react-native';

import { describeError } from '../../api/client';
import {
  describeDog,
  formatCustody,
  formatReportKind,
} from '../../domain/community';
import { formatAgo } from '../../domain/format';
import type {
  CommunityReport,
  CommunityReportDetail,
  CommunityReportStatus,
  CommunityReportUpdate,
  CommunityReportUpdateKind,
  Uuid,
} from '../../domain/types';
import {
  useCommunityReport,
  useFlagCommunityReport,
  useLinkableReports,
  useResolveCommunityReport,
} from '../../hooks/useCommunityReports';
import { useIsOnline } from '../../hooks/useConnectivity';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { shared, usePalette } from '../../ui/theme';
import { ErrorState } from '../common/ErrorState';
import { ReportUpdateForm, type UpdateDraft } from './ReportUpdateForm';

/**
 * The report chosen on the community map. What the map does not know (how to
 * reach who reported it, and what others added) is asked for here. Anyone can
 * add a comment or a sighting, or link it with a report of the other kind that
 * may be of the same dog. Its reporter can edit it, or say that the dog is back
 * home, and others can flag the report, the last two after a confirmation.
 */
export function CommunityReportCard({
  report,
  now,
  draft,
  onDraftChange,
  onEdit,
  onSelectReport,
  onClose,
}: {
  report: CommunityReport;
  now: number;
  /** What is being added to it, shown instead of the details. */
  draft: UpdateDraft | null;
  onDraftChange: (draft: UpdateDraft | null) => void;
  /** Open the form with this report, which is the person's own. */
  onEdit: (report: CommunityReportDetail) => void;
  /** Show the report at the other end of a link, which may be off the map. */
  onSelectReport: (reportId: Uuid) => void;
  onClose: () => void;
}) {
  const { client } = useServices();
  const colors = usePalette();
  const online = useIsOnline();
  const detailQuery = useCommunityReport(report.id);
  const resolve = useResolveCommunityReport(report.id);
  const flag = useFlagCommunityReport(report.id);
  const linkable = useLinkableReports(report, draft?.kind === 'match_link');
  const detail = detailQuery.data;
  const active = detail?.status === 'active';
  // An edit brings back a report that expired, but not one that was resolved.
  const editable =
    detail?.can_manage && (active || detail.status === 'expired');
  const { kind, pet_name, custody_state, location_note } = report;
  const confirmResolve = () =>
    Alert.alert(
      'Mark this report as resolved?',
      'This removes the report from the community map and cannot be undone.',
      [
        { text: 'Cancel', style: 'cancel' },
        {
          text: 'Mark as resolved',
          style: 'destructive',
          onPress: () => resolve.mutate(),
        },
      ],
    );
  const confirmFlag = () =>
    Alert.alert(
      'Flag this report?',
      'Flag spam, scams or abuse. An administrator will review it.',
      [
        { text: 'Cancel', style: 'cancel' },
        {
          text: 'Flag report',
          style: 'destructive',
          onPress: () => flag.mutate(),
        },
      ],
    );
  const text = { color: colors.text };
  const muted = [shared.small, { color: colors.muted }];

  const title = (
    <Text accessibilityRole="header" style={[styles.title, text]}>
      {formatReportKind(kind)}
      {pet_name === null ? '' : `: ${pet_name}`}
    </Text>
  );

  if (draft !== null && active) {
    return (
      <View
        style={[shared.card, styles.card, { backgroundColor: colors.card }]}
        testID="report-card"
      >
        <ScrollView
          keyboardDismissMode="on-drag"
          keyboardShouldPersistTaps="handled"
          style={styles.form}
          contentContainerStyle={styles.content}
        >
          {title}
          <ReportUpdateForm
            report={report}
            reports={linkable.data?.reports}
            reportsFailed={linkable.isError || !online}
            draft={draft}
            onDraftChange={onDraftChange}
          />
        </ScrollView>
      </View>
    );
  }

  return (
    <View
      style={[shared.card, styles.card, { backgroundColor: colors.card }]}
      testID="report-card"
    >
      <ScrollView style={styles.texts} contentContainerStyle={styles.content}>
        {title}
        {detail === undefined || ENDINGS[detail.status] === null ? null : (
          <Text style={text}>{ENDINGS[detail.status]}</Text>
        )}
        <Text style={text}>
          {kind === 'lost' ? 'Last seen' : 'Found'}{' '}
          {formatAgo(report.observed_at, now)}
          {location_note === null ? '' : ` · ${location_note}`}
        </Text>
        <Text style={text}>{describeDog(report)}</Text>
        {custody_state === null ? null : (
          <Text style={text}>{formatCustody(custody_state)}</Text>
        )}
        <Text style={text}>{report.description}</Text>
        {report.photos.length === 0 ? null : (
          <View style={styles.photos}>
            {report.photos.map(({ id, url }, index) => (
              <Image
                key={id}
                accessible
                accessibilityLabel={`Photo ${index + 1} of the dog`}
                source={{ uri: `${client.baseUrl}${url}` }}
                style={styles.photo}
              />
            ))}
          </View>
        )}
        {detail !== undefined ? (
          <Details detail={detail} now={now} onSelectReport={onSelectReport} />
        ) : detailQuery.isError || !online ? (
          <ErrorState
            title="Could not load the contact details"
            reason={describeError(detailQuery.error)}
            retrying={detailQuery.isFetching}
            onRetry={detailQuery.refetch}
            testID="report-error"
          />
        ) : (
          <ActivityIndicator accessibilityLabel="Loading the contact details" />
        )}
        <Text style={muted}>
          {detail?.can_manage ? 'Reported by you' : 'Reported'}{' '}
          {formatAgo(report.created_at, now)}
        </Text>
      </ScrollView>
      <View style={shared.cardActions}>
        {detail?.can_manage && detail.status !== 'reunited' ? (
          <View style={shared.cardAction}>
            <Button
              label="Mark as reunited"
              compact
              busy={resolve.isPending}
              onPress={confirmResolve}
              testID="resolve-report"
            />
          </View>
        ) : null}
        {editable ? (
          <View style={shared.cardAction}>
            <Button
              label="Edit"
              accessibilityLabel="Edit your report"
              variant="secondary"
              compact
              disabled={resolve.isPending}
              onPress={() => onEdit(detail)}
              testID="edit-report"
            />
          </View>
        ) : null}
        {active ? (
          <View style={shared.cardAction}>
            <Button
              label="Comment"
              accessibilityLabel="Add a comment or a sighting"
              variant="secondary"
              compact
              onPress={() => onDraftChange({ kind: 'comment', place: null })}
              testID="write-update"
            />
          </View>
        ) : null}
        {active && !detail.can_manage ? (
          <View style={shared.cardAction}>
            <Button
              label={flag.isSuccess ? 'Flagged' : 'Flag'}
              accessibilityLabel={
                flag.isSuccess ? 'Report flagged' : 'Flag this report as abuse'
              }
              variant="danger"
              compact
              busy={flag.isPending}
              disabled={flag.isSuccess}
              onPress={confirmFlag}
              testID="flag-report"
            />
          </View>
        ) : null}
        <View style={shared.cardAction}>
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

/** A report may be over: one opened from a link, or that has just expired. */
const ENDINGS: Record<CommunityReportStatus, string | null> = {
  active: null,
  reunited: 'This dog is back home.',
  expired: 'This report has expired.',
  removed: 'This report was removed.',
};

const UPDATE_VERBS: Record<CommunityReportUpdateKind, string> = {
  comment: 'commented',
  sighting: 'saw the dog',
  match_link: 'linked another report',
};

/** How to reach who reported the dog, and what others added. */
function Details({
  detail,
  now,
  onSelectReport,
}: {
  detail: CommunityReportDetail;
  now: number;
  onSelectReport: (reportId: Uuid) => void;
}) {
  const colors = usePalette();
  const contact = [detail.contact_name, detail.contact_info].filter(
    part => part !== null,
  );
  return (
    <>
      {contact.length === 0 ? null : (
        <Text selectable style={{ color: colors.text }}>
          Contact: {contact.join(', ')}
        </Text>
      )}
      {detail.updates.map(update => (
        <View key={update.id} testID={`report-update-${update.id}`}>
          <Text style={[shared.small, { color: colors.muted }]}>
            {update.author_name} {UPDATE_VERBS[update.kind]}{' '}
            {formatAgo(update.observed_at ?? update.created_at, now)}
          </Text>
          <Text style={{ color: colors.text }}>{update.body}</Text>
          {update.kind === 'match_link' ? (
            <LinkedReport
              linked={update.linked_report}
              onSelect={onSelectReport}
            />
          ) : null}
        </View>
      ))}
    </>
  );
}

/** The other end of a link: pressing it shows that report. */
function LinkedReport({
  linked,
  onSelect,
}: {
  linked: CommunityReportUpdate['linked_report'];
  onSelect: (reportId: Uuid) => void;
}) {
  const colors = usePalette();
  if (linked === null || linked.status === 'removed') {
    return (
      <Text style={[shared.small, { color: colors.muted }]}>
        The linked report was removed.
      </Text>
    );
  }
  const lost = linked.kind === 'lost';
  return (
    <View style={styles.linked}>
      <Button
        label={linked.pet_name ?? 'Could be the same dog'}
        variant="secondary"
        compact
        badge={{ text: lost ? 'Lost' : 'Found', urgent: lost }}
        onPress={() => onSelect(linked.id)}
        testID={`linked-report-${linked.id}`}
      />
    </View>
  );
}

const styles = StyleSheet.create({
  // The keyboard leaves it less room than it asks for.
  card: {
    flexShrink: 1,
  },
  form: {
    flexGrow: 0,
  },
  // A long report scrolls: the map above keeps its room.
  texts: {
    flexGrow: 0,
    maxHeight: 240,
  },
  content: {
    gap: 6,
  },
  title: {
    fontSize: 16,
    fontWeight: '700',
  },
  photos: {
    flexDirection: 'row',
    gap: 8,
  },
  linked: {
    alignItems: 'flex-start',
    marginTop: 4,
  },
  photo: {
    width: 88,
    height: 88,
    borderRadius: 8,
  },
});
