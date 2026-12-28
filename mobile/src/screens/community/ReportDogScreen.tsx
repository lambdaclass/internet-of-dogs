/**
 * Report a dog that somebody lost or found, at a place picked on the map.
 * Anyone can then see the report, with or without an account.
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
} from '../../domain/community';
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
  CommunityReportKind,
  CustodyState,
  DogSize,
} from '../../domain/types';
import { useCreateCommunityReport } from '../../hooks/useCommunityReports';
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

const NO_TEXTS = {
  petName: '',
  colors: '',
  breed: '',
  description: '',
  locationNote: '',
  contactName: '',
  contactInfo: '',
};

/** `null` for a text left blank. */
const optional = (text: string) => text.trim() || null;

export function ReportDogScreen({ navigation, route }: Props) {
  const colors = usePalette();
  const insets = useSafeAreaInsets();
  const { region } = route.params;
  const [kind, setKind] = useState<CommunityReportKind>('lost');
  const [place, setPlace] = useState<Coordinate | null>(
    region && { latitude: region.latitude, longitude: region.longitude },
  );
  const [hoursAgo, setHoursAgo] = useState<number>(0);
  const [size, setSize] = useState<DogSize>('unknown');
  const [collar, setCollar] = useState<CollarAnswer>('unknown');
  const [custody, setCustody] = useState<CustodyState | null>(null);
  const [texts, setTexts] = useState(NO_TEXTS);
  const [photos, setPhotos] = useState<PickedPhoto[]>([]);
  const create = useCreateCommunityReport();
  const disabled = create.isPending;

  const lost = kind === 'lost';
  const complete =
    place !== null &&
    optional(texts.colors) !== null &&
    optional(texts.description) !== null &&
    // Whoever lost a dog knows its name; the server insists on it.
    (!lost || optional(texts.petName) !== null);

  const pickPlace = (event: MapPressEvent) => {
    if (!disabled) {
      setPlace(event.nativeEvent.coordinate);
    }
  };
  const submit = () => {
    if (place !== null) {
      create.mutate(
        {
          kind,
          pet_name: optional(texts.petName),
          size,
          colors: texts.colors.trim(),
          breed: optional(texts.breed),
          has_collar: collar,
          custody_state: lost ? null : custody,
          description: texts.description.trim(),
          ...normalizeCoordinate(place),
          location_note: optional(texts.locationNote),
          observed_at: hoursAgoToTimestamp(hoursAgo),
          contact_name: optional(texts.contactName),
          contact_info: optional(texts.contactInfo),
          photos: photos.map(({ payload }) => payload),
        },
        { onSuccess: () => navigation.goBack() },
      );
    }
  };

  /** The props of the `Field` that edits `texts[name]`. */
  const field = (name: keyof typeof NO_TEXTS) => ({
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
      <SegmentedControl
        label="Report"
        options={KINDS}
        value={kind}
        onChange={setKind}
        format={formatReportKind}
        testID="report-kind"
        disabled={disabled}
      />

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
        {lost ? 'Last seen how long ago?' : 'Found how long ago?'}
      </Text>
      <SegmentedControl
        label="How long ago"
        options={HOURS_AGO}
        value={hoursAgo}
        onChange={setHoursAgo}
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
      <PhotosField photos={photos} onChange={setPhotos} disabled={disabled} />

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
        {REPORT_TTL_DAYS} days or until you mark the dog as reunited.
      </Text>

      {create.isError ? (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          Could not send the report: {describePostError(create.error)}
        </Text>
      ) : null}
      <Button
        label="Send report"
        busy={disabled}
        disabled={!complete}
        onPress={submit}
        testID="send-report"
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
