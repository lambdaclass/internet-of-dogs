import React, { useState } from 'react';
import { StyleSheet, Text, TextInput, View } from 'react-native';

import {
  formatHoursAgo,
  HOURS_AGO,
  hoursAgoToTimestamp,
} from '../../domain/community';
import { normalizeCoordinate, type Coordinate } from '../../domain/geo';
import {
  REPORT_AUTHOR_NAME_MAX_LENGTH,
  REPORT_UPDATE_BODY_MAX_LENGTH,
} from '../../domain/limits';
import type { Uuid } from '../../domain/types';
import { useAddCommunityReportUpdate } from '../../hooks/useCommunityReports';
import { Button } from '../../ui/Button';
import { SegmentedControl } from '../../ui/SegmentedControl';
import { shared, usePalette } from '../../ui/theme';

const KINDS = ['comment', 'sighting'] as const;

/** What is being written, kept by the screen, whose map says the place. */
export interface UpdateDraft {
  kind: (typeof KINDS)[number];
  /** Where they saw the dog; `null` until they tap the map. */
  place: Coordinate | null;
}

const KIND_LABELS = { comment: 'Comment', sighting: 'I saw it' } as const;

/** Adds a comment or a sighting to a report, for everyone to read. */
export function ReportUpdateForm({
  reportId,
  draft,
  onDraftChange,
}: {
  reportId: Uuid;
  draft: UpdateDraft;
  /** `null`: posted, or given up. */
  onDraftChange: (draft: UpdateDraft | null) => void;
}) {
  const colors = usePalette();
  const [body, setBody] = useState('');
  const [author, setAuthor] = useState('');
  const [hoursAgo, setHoursAgo] = useState<number>(0);
  const add = useAddCommunityReportUpdate(reportId);
  const busy = add.isPending;
  const { kind, place } = draft;
  const sighting = kind === 'sighting';
  const close = () => onDraftChange(null);

  const post = () => {
    const text = { body: body.trim(), author_name: author.trim() || null };
    if (kind === 'comment') {
      add.mutate({ kind, ...text }, { onSuccess: close });
    } else if (place !== null) {
      add.mutate(
        {
          kind,
          ...text,
          ...normalizeCoordinate(place),
          // The server's own clock says when "now" is.
          observed_at: hoursAgo === 0 ? null : hoursAgoToTimestamp(hoursAgo),
        },
        { onSuccess: close },
      );
    }
  };

  const input = [
    shared.input,
    {
      color: colors.text,
      borderColor: colors.border,
      backgroundColor: colors.background,
    },
  ];
  return (
    <View style={styles.form} testID="report-update-form">
      <SegmentedControl
        label="What to add"
        options={KINDS}
        value={kind}
        onChange={option => onDraftChange({ kind: option, place })}
        format={option => KIND_LABELS[option]}
        testID="update-kind"
        disabled={busy}
      />
      {sighting ? (
        <>
          <Text style={{ color: colors.text }}>
            {place === null
              ? 'Tap the map where you saw the dog.'
              : 'The pin is where you saw the dog. Tap the map to move it.'}
          </Text>
          <SegmentedControl
            label="Seen how long ago"
            options={HOURS_AGO}
            value={hoursAgo}
            onChange={setHoursAgo}
            format={formatHoursAgo}
            testID="update-hours-ago"
            disabled={busy}
          />
        </>
      ) : null}
      <TextInput
        accessibilityLabel="Message"
        editable={!busy}
        maxLength={REPORT_UPDATE_BODY_MAX_LENGTH}
        multiline
        onChangeText={setBody}
        placeholder={
          sighting
            ? 'What was it doing? Which way did it go?'
            : 'Write something helpful'
        }
        placeholderTextColor={colors.muted}
        style={[input, styles.body]}
        testID="update-body"
        value={body}
      />
      <TextInput
        accessibilityLabel="Your name, optional"
        autoCapitalize="words"
        editable={!busy}
        maxLength={REPORT_AUTHOR_NAME_MAX_LENGTH}
        onChangeText={setAuthor}
        placeholder="Your name (optional)"
        placeholderTextColor={colors.muted}
        style={input}
        testID="update-author"
        value={author}
      />
      <Text style={[shared.small, { color: colors.muted }]}>
        Everyone can read this. Without a name, it is signed with your community
        handle, or “Member”.
      </Text>
      <View style={shared.cardActions}>
        <View style={shared.cardAction}>
          <Button
            label={sighting ? 'Post sighting' : 'Post comment'}
            compact
            busy={busy}
            disabled={body.trim() === '' || (sighting && place === null)}
            onPress={post}
            testID="post-update"
          />
        </View>
        <View style={shared.cardAction}>
          <Button
            label="Cancel"
            variant="secondary"
            compact
            disabled={busy}
            onPress={close}
            testID="cancel-update"
          />
        </View>
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  form: {
    gap: 8,
  },
  body: {
    minHeight: 64,
    textAlignVertical: 'top',
  },
});
