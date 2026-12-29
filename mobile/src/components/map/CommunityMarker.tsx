import React, { memo } from 'react';
import { Circle, Marker } from 'react-native-maps';

import type { CommunityPet } from '../../domain/types';
import { usePalette } from '../../ui/theme';
import { LabeledPin, PIN_TIP, pinCenterOffset } from './LabeledPin';
import { useTracksViewChanges } from './useTracksViewChanges';

/** Readable on both Apple's and Google's map, light or dark. */
const COMMUNITY_COLOR = '#0f766e';
const LOST_COLOR = '#dc2626';
const AREA_FILL = 'rgba(15, 118, 110, 0.15)';
/** Apple's map only: Google's draws the outline solid. */
const AREA_DASH = [6, 6];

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
        anchor={PIN_TIP}
        centerOffset={pinCenterOffset('round')}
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
        <LabeledPin
          label={pet.is_lost ? `LOST ${pet.name}` : pet.name}
          color={color}
          labelColor={pet.is_lost ? colors.error : colors.text}
        />
      </Marker>
    </>
  );
});
