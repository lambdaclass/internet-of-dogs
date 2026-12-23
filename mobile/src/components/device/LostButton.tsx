import React from 'react';

import type { Device } from '../../domain/types';
import { useLostPet } from '../../hooks/useLostPet';
import { Button } from '../../ui/Button';

/**
 * Reports the pet lost, for the default time and after a confirmation, or
 * marks it as found. Its details offer other durations (`LostPetSection`).
 */
export function LostButton({ device, now }: { device: Device; now: number }) {
  const { isLost, pending, confirmReportLost, markFound } = useLostPet(
    device,
    now,
  );
  return (
    <Button
      label={isLost ? 'Mark as found' : 'Report lost'}
      accessibilityLabel={
        isLost
          ? `Mark ${device.name} as found`
          : `Report ${device.name} as lost`
      }
      variant={isLost ? 'primary' : 'danger'}
      compact
      busy={pending}
      onPress={() => (isLost ? markFound() : confirmReportLost())}
      testID={`lost-toggle-${device.id}`}
    />
  );
}
