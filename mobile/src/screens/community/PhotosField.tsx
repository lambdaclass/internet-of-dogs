import React, { useState, type Dispatch, type SetStateAction } from 'react';
import { Image, Pressable, StyleSheet, Text, View } from 'react-native';

import type {
  PhotoPickerResult,
  PhotoProblem,
  PhotoSource,
  PickedPhoto,
} from '../../api/photoPicker';
import { REPORT_MAX_PHOTOS } from '../../domain/limits';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { shared, usePalette } from '../../ui/theme';

const PROBLEMS: Record<
  PhotoProblem | Exclude<PhotoPickerResult['status'], 'picked' | 'cancelled'>,
  string
> = {
  too_many: `A report can have at most ${REPORT_MAX_PHOTOS} photos.`,
  too_large: 'A photo is too large. Choose another one.',
  unsupported: 'A photo could not be used. Choose a JPEG, PNG or WebP image.',
  unreadable:
    'A photo could not be read. If it is not on this phone, check your connection and try again.',
  denied:
    'To add photos, allow Internet of Dogs to use the camera and your photos in the system settings.',
  no_camera: 'The camera is not available. Choose photos instead.',
  failed: 'Could not get the photo. Please try again.',
};

/** The photos of a report: chosen from the phone or taken now, and shown. */
export function PhotosField({
  photos,
  onChange,
  disabled,
}: {
  photos: readonly PickedPhoto[];
  onChange: Dispatch<SetStateAction<PickedPhoto[]>>;
  disabled: boolean;
}) {
  const { photoPicker } = useServices();
  const colors = usePalette();
  const [picking, setPicking] = useState<PhotoSource | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const room = REPORT_MAX_PHOTOS - photos.length;

  const pick = async (source: PhotoSource) => {
    setPicking(source);
    setProblem(null);
    const result = await photoPicker.pick(source, room);
    setPicking(null);
    if (result.status === 'picked') {
      onChange(current =>
        [...current, ...result.photos].slice(0, REPORT_MAX_PHOTOS),
      );
      setProblem(result.problem && PROBLEMS[result.problem]);
    } else if (result.status !== 'cancelled') {
      setProblem(PROBLEMS[result.status]);
    }
  };
  const remove = (photo: PickedPhoto) => {
    setProblem(null);
    onChange(current => current.filter(other => other !== photo));
  };

  /** The props that the two buttons share. */
  const button = (source: PhotoSource) => ({
    variant: 'secondary' as const,
    compact: true,
    busy: picking === source,
    disabled: disabled || picking !== null || room === 0,
    onPress: () => pick(source),
  });
  return (
    <View style={styles.field}>
      <Text style={{ color: colors.text }}>
        Photos (optional, up to {REPORT_MAX_PHOTOS})
      </Text>
      {photos.length === 0 ? null : (
        <View style={styles.photos}>
          {photos.map((photo, index) => (
            <View key={photo.uri}>
              <Image
                accessible
                accessibilityLabel={`Photo ${index + 1}`}
                source={{ uri: photo.uri }}
                style={styles.photo}
                testID={`report-photo-${index}`}
              />
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={`Remove photo ${index + 1}`}
                accessibilityState={{ disabled }}
                disabled={disabled}
                hitSlop={8}
                onPress={() => remove(photo)}
                style={[
                  styles.remove,
                  { backgroundColor: colors.card, borderColor: colors.border },
                ]}
                testID={`remove-photo-${index}`}
              >
                <Text style={{ color: colors.text }}>✕</Text>
              </Pressable>
            </View>
          ))}
        </View>
      )}
      <View style={shared.cardActions}>
        <View style={shared.cardAction}>
          <Button
            {...button('library')}
            label="Choose photos"
            testID="choose-photos"
          />
        </View>
        <View style={shared.cardAction}>
          <Button
            {...button('camera')}
            label="Take photo"
            testID="take-photo"
          />
        </View>
      </View>
      {problem === null ? null : (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          {problem}
        </Text>
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  field: {
    gap: 8,
  },
  photos: {
    flexDirection: 'row',
    gap: 12,
  },
  photo: {
    width: 88,
    height: 88,
    borderRadius: 8,
  },
  remove: {
    position: 'absolute',
    top: 4,
    right: 4,
    width: 28,
    height: 28,
    borderRadius: 14,
    borderWidth: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
});
