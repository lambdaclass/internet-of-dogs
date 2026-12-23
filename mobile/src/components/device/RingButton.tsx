import React from 'react';

import type { Device } from '../../domain/types';
import { useRing } from '../../hooks/useRing';
import { Button } from '../../ui/Button';

/**
 * Asks the collar to ring, then counts down the server's cooldown. It says
 * "Queued", never "Ringing": the server only records the request.
 */
export function RingButton({
  device,
  label = 'Ring',
}: {
  device: Device;
  label?: string;
}) {
  const { request, sending, secondsLeft } = useRing(device);
  const queued = secondsLeft > 0;
  return (
    <Button
      label={sending ? 'Sending…' : queued ? `Queued (${secondsLeft}s)` : label}
      accessibilityLabel={
        queued
          ? `Ring request for ${device.name} queued`
          : `Request a ring on ${device.name}'s collar`
      }
      variant="secondary"
      compact
      busy={sending}
      disabled={queued}
      onPress={request}
      testID={`ring-${device.id}`}
    />
  );
}
