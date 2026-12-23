/**
 * Report a dog that wears no collar, lost or found, at a place picked on the
 * map. Everybody signed in can then see the report on the community map.
 */

import React, { useState } from 'react';
import {
  Platform,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from 'react-native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import MapView, {
  Marker,
  PROVIDER_GOOGLE,
  type MapPressEvent,
} from 'react-native-maps';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { describeError } from '../../api/client';
import { formatReportKind } from '../../domain/community';
import { normalizeCoordinate, type Coordinate } from '../../domain/geo';
import {
  REPORT_CONTACT_NOTE_MAX_LENGTH,
  REPORT_DESCRIPTION_MAX_LENGTH,
  REPORT_PET_NAME_MAX_LENGTH,
} from '../../domain/limits';
import type { CommunityReportKind } from '../../domain/types';
import { useCreateCommunityReport } from '../../hooks/useCommunityReports';
import type { RootStackParamList } from '../../navigation/types';
import { Button } from '../../ui/Button';
import { SegmentedControl } from '../../ui/SegmentedControl';
import { shared, usePalette } from '../../ui/theme';

type Props = NativeStackScreenProps<RootStackParamList, 'ReportDog'>;

const KINDS: readonly CommunityReportKind[] = ['lost', 'found'];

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
  const [petName, setPetName] = useState('');
  const [description, setDescription] = useState('');
  const [contactNote, setContactNote] = useState('');
  const create = useCreateCommunityReport();

  const pickPlace = (event: MapPressEvent) => {
    if (!create.isPending) {
      setPlace(event.nativeEvent.coordinate);
    }
  };
  const submit = () => {
    if (place !== null) {
      create.mutate(
        {
          kind,
          pet_name: optional(petName),
          description: description.trim(),
          contact_note: optional(contactNote),
          ...normalizeCoordinate(place),
        },
        { onSuccess: () => navigation.goBack() },
      );
    }
  };

  const inputStyle = [
    shared.input,
    {
      color: colors.text,
      borderColor: colors.border,
      backgroundColor: colors.card,
    },
  ];
  const inputProps = {
    editable: !create.isPending,
    placeholderTextColor: colors.muted,
  };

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
        disabled={create.isPending}
      />

      <Text style={{ color: colors.text }}>
        {kind === 'lost'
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

      <Text style={{ color: colors.text }}>Pet name (optional)</Text>
      <TextInput
        {...inputProps}
        accessibilityLabel="Pet name, optional"
        autoCapitalize="words"
        maxLength={REPORT_PET_NAME_MAX_LENGTH}
        onChangeText={setPetName}
        style={inputStyle}
        testID="report-pet-name"
        value={petName}
      />
      <Text style={{ color: colors.text }}>Description</Text>
      <TextInput
        {...inputProps}
        accessibilityLabel="Description"
        maxLength={REPORT_DESCRIPTION_MAX_LENGTH}
        multiline
        onChangeText={setDescription}
        placeholder="Size, color, collar, behavior…"
        style={[inputStyle, styles.description]}
        testID="report-description"
        value={description}
      />
      <Text style={{ color: colors.text }}>Contact note (optional)</Text>
      <TextInput
        {...inputProps}
        accessibilityLabel="Contact note, optional"
        maxLength={REPORT_CONTACT_NOTE_MAX_LENGTH}
        onChangeText={setContactNote}
        placeholder="How to reach you"
        style={inputStyle}
        testID="report-contact-note"
        value={contactNote}
      />
      <Text style={[shared.small, { color: colors.muted }]}>
        Everyone who uses the community map can see all of this for 7 days, or
        until you mark it as resolved.
      </Text>

      {create.isError ? (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          Could not send the report: {describeError(create.error)}
        </Text>
      ) : null}
      <Button
        label="Send report"
        busy={create.isPending}
        disabled={place === null || description.trim() === ''}
        onPress={submit}
        testID="send-report"
      />
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  map: {
    height: 240,
    borderRadius: 12,
    overflow: 'hidden',
  },
  description: {
    minHeight: 96,
    textAlignVertical: 'top',
  },
});
