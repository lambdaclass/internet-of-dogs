/**
 * Report a dog that somebody lost or found, at a place picked on the map, or
 * edit one's own report. Anyone can see it, with or without an account.
 */

import React, { useState } from 'react';
import {
  Platform,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
  type TextInputProps,
} from 'react-native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import MapView, {
  Marker,
  PROVIDER_GOOGLE,
  type MapPressEvent,
} from 'react-native-maps';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import type { PickedPhoto } from '../../api/photoPicker';
import {
  formatHoursAgo,
  formatReportKind,
  HOURS_AGO,
  hoursAgoToTimestamp,
  reportChanges,
} from '../../domain/community';
import { formatAgo } from '../../domain/format';
import { normalizeCoordinate, type Coordinate } from '../../domain/geo';
import {
  REPORT_BREED_MAX_LENGTH,
  REPORT_COLORS_MAX_LENGTH,
  REPORT_CONTACT_INFO_MAX_LENGTH,
  REPORT_CONTACT_NAME_MAX_LENGTH,
  REPORT_DESCRIPTION_MAX_LENGTH,
  REPORT_LOCATION_NOTE_MAX_LENGTH,
  REPORT_PET_NAME_MAX_LENGTH,
  REPORT_TTL_DAYS,
} from '../../domain/limits';
import type {
  CollarAnswer,
  CommunityReportDetail,
  CommunityReportKind,
  CustodyState,
  DogSize,
} from '../../domain/types';
import {
  useCreateCommunityReport,
  useUpdateCommunityReport,
} from '../../hooks/useCommunityReports';
import type { RootStackParamList } from '../../navigation/types';
import { describePostError } from '../../ui/alertFailure';
import { Button } from '../../ui/Button';
import { SegmentedControl } from '../../ui/SegmentedControl';
import { shared, usePalette } from '../../ui/theme';
import { PhotosField } from './PhotosField';

type Props = NativeStackScreenProps<RootStackParamList, 'ReportDog'>;

const KINDS: readonly CommunityReportKind[] = ['lost', 'found'];

const SIZES: Record<DogSize, string> = {
  small: 'Small',
  medium: 'Medium',
  large: 'Large',
  unknown: 'Not sure',
};

const COLLARS: Record<CollarAnswer, string> = {
  yes: 'Yes',
  no: 'No',
  unknown: 'Not sure',
};

const CUSTODY: Record<CustodyState, string> = {
  with_finder: 'Safe with me',
  roaming: 'Still loose',
};

const keysOf = <T extends string>(labels: Record<T, string>) =>
  Object.keys(labels) as T[];

/** The texts of the form: those of `report`, or none. */
const textsOf = (report: CommunityReportDetail | undefined) => ({
  petName: report?.pet_name ?? '',
  colors: report?.colors ?? '',
  breed: report?.breed ?? '',
  description: report?.description ?? '',
  locationNote: report?.location_note ?? '',
  contactName: report?.contact_name ?? '',
  contactInfo: report?.contact_info ?? '',
});

/** `null` for a text left blank. */
const optional = (text: string) => text.trim() || null;

export function ReportDogScreen({ navigation, route }: Props) {
  const colors = usePalette();
  const insets = useSafeAreaInsets();
  /** The report being edited, as it was when the form opened. */
  const { region, report } = route.params;
  const [kind, setKind] = useState<CommunityReportKind>(report?.kind ?? 'lost');
  const [place, setPlace] = useState<Coordinate | null>(() => {
    const start = report ?? region;
    return start && { latitude: start.latitude, longitude: start.longitude };
  });
  /** `null`: when the report being edited says. */
  const [hoursAgo, setHoursAgo] = useState<number | null>(report ? null : 0);
  const [size, setSize] = useState<DogSize>(report?.size ?? 'unknown');
  const [collar, setCollar] = useState<CollarAnswer>(
    report?.has_collar ?? 'unknown',
  );
  const [custody, setCustody] = useState<CustodyState | null>(
    report?.custody_state ?? null,
  );
  const [texts, setTexts] = useState(() => textsOf(report));
  const [photos, setPhotos] = useState<PickedPhoto[]>([]);
  const create = useCreateCommunityReport();
  const update = useUpdateCommunityReport();
  const { error, isError, isPending: disabled } = report ? update : create;

  const lost = kind === 'lost';
  /** What a new report and an edited one have in common. */
  const fields = {
    pet_name: optional(texts.petName),
    size,
    colors: texts.colors.trim(),
    breed: optional(texts.breed),
    has_collar: collar,
    custody_state: lost ? null : custody,
    description: texts.description.trim(),
    location_note: optional(texts.locationNote),
    contact_name: optional(texts.contactName),
    contact_info: optional(texts.contactInfo),
  };
  const complete =
    place !== null &&
    fields.colors !== '' &&
    fields.description !== '' &&
    // Whoever lost a dog knows its name; the server insists on it.
    (!lost || fields.pet_name !== null);
  /** What saving would change in the report being edited. */
  const changes = () =>
    report && place
      ? reportChanges(report, {
          ...fields,
          place,
          observed_at: hoursAgo === null ? null : hoursAgoToTimestamp(hoursAgo),
        })
      : null;

  const pickPlace = (event: MapPressEvent) => {
    if (!disabled) {
      setPlace(event.nativeEvent.coordinate);
    }
  };
  const done = { onSuccess: () => navigation.goBack() };
  const submit = () => {
    if (report !== undefined) {
      const patch = changes();
      if (patch !== null) {
        update.mutate({ reportId: report.id, patch }, done);
      }
    } else if (place !== null) {
      create.mutate(
        {
          kind,
          ...fields,
          ...normalizeCoordinate(place),
          observed_at: hoursAgoToTimestamp(hoursAgo ?? 0),
          photos: photos.map(({ payload }) => payload),
        },
        done,
      );
    }
  };
  const chooseHoursAgo = (hours: number) =>
    setHoursAgo(current =>
      // A time chosen by mistake can be given up: the report has its own.
      report !== undefined && hours === current ? null : hours,
    );

  /** The props of the `Field` that edits `texts[name]`. */
  const field = (name: keyof typeof texts) => ({
    editable: !disabled,
    onChangeText: (text: string) =>
      setTexts(current => ({ ...current, [name]: text })),
    value: texts[name],
  });

  return (
    <ScrollView
      automaticallyAdjustKeyboardInsets
      keyboardShouldPersistTaps="handled"
      style={[shared.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={[
        shared.content,
        { paddingBottom: insets.bottom + 24 },
      ]}
    >
      {report ? (
        <Text
          accessibilityRole="header"
          style={[styles.kind, { color: colors.text }]}
        >
          {formatReportKind(kind)}
        </Text>
      ) : (
        <SegmentedControl
          label="Report"
          options={KINDS}
          value={kind}
          onChange={setKind}
          format={formatReportKind}
          testID="report-kind"
          disabled={disabled}
        />
      )}

      <Text style={{ color: colors.text }}>
        {lost
          ? 'Tap the map where the dog was last seen.'
          : 'Tap the map where you found the dog.'}
      </Text>
      <View style={styles.map}>
        <MapView
          initialRegion={region ?? undefined}
          onPress={pickPlace}
          // Or a tap on a park or a shop of Google's map would not be a press.
          poiClickEnabled={false}
          // Apple Maps on iOS (the default provider there).
          provider={Platform.OS === 'android' ? PROVIDER_GOOGLE : undefined}
          style={StyleSheet.absoluteFill}
          testID="report-map"
          toolbarEnabled={false}
        >
          {place === null ? null : (
            <Marker coordinate={place} testID="report-place" />
          )}
        </MapView>
      </View>
      <Field
        {...field('locationNote')}
        label="About the place"
        isOptional
        maxLength={REPORT_LOCATION_NOTE_MAX_LENGTH}
        placeholder="Near the north gate of the park"
        testID="report-location-note"
      />
      <Text style={{ color: colors.text }}>
        {lost ? 'Last seen' : 'Found'}{' '}
        {report ? formatAgo(report.observed_at) : 'how long ago?'}
      </Text>
      {report ? (
        <Text style={[shared.small, { color: colors.muted }]}>
          {hoursAgo === null
            ? 'Choose a time only to change it.'
            : 'It will be changed. Press the chosen time again to keep the old one.'}
        </Text>
      ) : null}
      <SegmentedControl
        label="How long ago"
        options={HOURS_AGO}
        value={hoursAgo}
        onChange={chooseHoursAgo}
        format={formatHoursAgo}
        testID="report-hours-ago"
        disabled={disabled}
      />

      <Field
        {...field('petName')}
        label="Pet name"
        isOptional={!lost}
        autoCapitalize="words"
        maxLength={REPORT_PET_NAME_MAX_LENGTH}
        testID="report-pet-name"
      />
      <Text style={{ color: colors.text }}>Size</Text>
      <SegmentedControl
        label="Size"
        options={keysOf(SIZES)}
        value={size}
        onChange={setSize}
        format={option => SIZES[option]}
        testID="report-size"
        disabled={disabled}
      />
      <Field
        {...field('colors')}
        label="Colors"
        maxLength={REPORT_COLORS_MAX_LENGTH}
        placeholder="Brown, white chest"
        testID="report-colors"
      />
      <Field
        {...field('breed')}
        label="Breed"
        isOptional
        maxLength={REPORT_BREED_MAX_LENGTH}
        testID="report-breed"
      />
      <Text style={{ color: colors.text }}>Wearing a collar?</Text>
      <SegmentedControl
        label="Wearing a collar"
        options={keysOf(COLLARS)}
        value={collar}
        onChange={setCollar}
        format={option => COLLARS[option]}
        testID="report-collar"
        disabled={disabled}
      />
      {lost ? null : (
        <>
          <Text style={{ color: colors.text }}>
            Where is it now? (optional)
          </Text>
          <SegmentedControl
            label="Where the dog is now"
            options={keysOf(CUSTODY)}
            value={custody}
            onChange={setCustody}
            format={option => CUSTODY[option]}
            testID="report-custody"
            disabled={disabled}
          />
        </>
      )}
      <Field
        {...field('description')}
        label="Description"
        maxLength={REPORT_DESCRIPTION_MAX_LENGTH}
        multiline
        placeholder="Behavior, marks, tags…"
        testID="report-description"
      />
      {report ? null : (
        <PhotosField photos={photos} onChange={setPhotos} disabled={disabled} />
      )}

      <Field
        {...field('contactName')}
        label="Your name"
        isOptional
        autoCapitalize="words"
        maxLength={REPORT_CONTACT_NAME_MAX_LENGTH}
        testID="report-contact-name"
      />
      <Field
        {...field('contactInfo')}
        label="Phone or email"
        isOptional
        autoCapitalize="none"
        maxLength={REPORT_CONTACT_INFO_MAX_LENGTH}
        placeholder="How to reach you"
        testID="report-contact-info"
      />
      <Text style={[shared.small, { color: colors.muted }]}>
        All of this is public: anyone can see it, even without an account, for{' '}
        {report ? 'another ' : ''}
        {REPORT_TTL_DAYS} days or until you mark the dog as reunited.
        {report ? ' The kind of report and its photos cannot be changed.' : ''}
      </Text>

      {isError ? (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          Could not {report ? 'save' : 'send'} the report:{' '}
          {describePostError(error)}
        </Text>
      ) : null}
      <Button
        label={report ? 'Save changes' : 'Send report'}
        busy={disabled}
        disabled={!complete || (report !== undefined && changes() === null)}
        onPress={submit}
        testID={report ? 'save-report' : 'send-report'}
      />
    </ScrollView>
  );
}

/** A text of the report under its label. */
function Field({
  label,
  isOptional = false,
  ...input
}: TextInputProps & { label: string; isOptional?: boolean }) {
  const colors = usePalette();
  return (
    <View style={styles.field}>
      <Text style={{ color: colors.text }}>
        {isOptional ? `${label} (optional)` : label}
      </Text>
      <TextInput
        {...input}
        accessibilityLabel={isOptional ? `${label}, optional` : label}
        placeholderTextColor={colors.muted}
        style={[
          shared.input,
          {
            color: colors.text,
            borderColor: colors.border,
            backgroundColor: colors.card,
          },
          input.multiline ? styles.multiline : null,
        ]}
      />
    </View>
  );
}

const styles = StyleSheet.create({
  kind: {
    fontSize: 18,
    fontWeight: '600',
  },
  map: {
    height: 240,
    borderRadius: 12,
    overflow: 'hidden',
  },
  field: {
    gap: 8,
  },
  multiline: {
    minHeight: 96,
    textAlignVertical: 'top',
  },
});
