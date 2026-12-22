import React, { memo } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { Circle, Marker } from 'react-native-maps';

import type { CommunityPet } from '../../domain/types';
import { usePalette } from '../../ui/theme';
import { useTracksViewChanges } from './useTracksViewChanges';

/** Readable on both Apple's and Google's map, light or dark. */
const COMMUNITY_COLOR = '#0f766e';
const LOST_COLOR = '#dc2626';
const AREA_FILL = 'rgba(15, 118, 110, 0.15)';
/** Apple's map only: Google's draws the outline solid. */
const AREA_DASH = [6, 6];

const TIP = { x: 0.5, y: 1 };

export interface CommunityMarkerProps {
  /** Must keep its identity while unchanged: the marker is memoized. */
  pet: CommunityPet;
  /** `4 min ago`: how old the position is. */
  age: string;
}

/**
 * Another owner's pet: a red pin where a lost pet was last seen, otherwise a
 * teal one, in the middle of the area it stands for when its position is
 * approximate. Tapping it shows the owner's handle, if they have one.
 */
export const CommunityMarker = memo(function CommunityMarkerView({
  pet,
  age,
}: CommunityMarkerProps) {
  const colors = usePalette();
  const color = pet.is_lost ? LOST_COLOR : COMMUNITY_COLOR;
  const coordinate = { latitude: pet.latitude, longitude: pet.longitude };
  const tracksViewChanges = useTracksViewChanges(
    `${pet.name}|${color}|${colors.card}`,
  );

  return (
    <>
      {pet.is_approximate && pet.approximate_radius_m !== null ? (
        <Circle
          center={coordinate}
          fillColor={AREA_FILL}
          lineDashPattern={AREA_DASH}
          radius={pet.approximate_radius_m}
          strokeColor={COMMUNITY_COLOR}
          strokeWidth={1}
          testID={`community-area-${pet.pet_id}`}
        />
      ) : null}
      <Marker
        accessibilityLabel={`${pet.name}, ${
          pet.is_lost ? 'lost pet' : 'community pet'
        }`}
        anchor={TIP}
        coordinate={coordinate}
        description={[
          pet.owner_handle === null ? null : `Owned by ${pet.owner_handle}`,
          `${pet.is_approximate ? 'Around here' : 'Seen here'} ${age}`,
        ]
          .filter(part => part !== null)
          .join(' · ')}
        identifier={pet.pet_id}
        testID={`community-${pet.pet_id}`}
        title={pet.is_lost ? `LOST: ${pet.name}` : pet.name}
        tracksViewChanges={tracksViewChanges}
        zIndex={pet.is_lost ? 2 : 1}
      >
        <View style={styles.marker}>
          <Text
            numberOfLines={1}
            style={[
              styles.name,
              {
                color: pet.is_lost ? colors.error : colors.text,
                backgroundColor: colors.card,
                borderColor: color,
              },
            ]}
          >
            {pet.is_lost ? `LOST ${pet.name}` : pet.name}
          </Text>
          <View style={[styles.head, { backgroundColor: color }]} />
          <View style={[styles.tip, { borderTopColor: color }]} />
        </View>
      </Marker>
    </>
  );
});

const styles = StyleSheet.create({
  // Fixed width, so the tip stays on the position whatever the name.
  marker: {
    width: 140,
    alignItems: 'center',
  },
  name: {
    maxWidth: 140,
    marginBottom: 2,
    fontSize: 11,
    fontWeight: '700',
    borderWidth: 1,
    borderRadius: 6,
    paddingHorizontal: 5,
    paddingVertical: 1,
    overflow: 'hidden',
  },
  head: {
    width: 22,
    height: 22,
    borderRadius: 11,
    borderWidth: 3,
    borderColor: '#ffffff',
  },
  tip: {
    width: 0,
    height: 0,
    marginTop: -2,
    borderLeftWidth: 5,
    borderRightWidth: 5,
    borderTopWidth: 8,
    borderLeftColor: 'transparent',
    borderRightColor: 'transparent',
  },
});
