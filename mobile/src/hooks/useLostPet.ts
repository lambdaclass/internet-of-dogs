import { Alert } from 'react-native';
import {
  useMutation,
  useMutationState,
  useQueryClient,
} from '@tanstack/react-query';

import { describeError } from '../api/client';
import { mutationKeys } from '../api/queryKeys';
import { applyWsEvent } from '../api/wsCacheSync';
import { isDeviceLost } from '../domain/format';
import { LOST_TTL_DEFAULT_HOURS } from '../domain/limits';
import type { Device } from '../domain/types';
import { useServices } from '../services';
import { alertFailure } from '../ui/alertFailure';

/** Hours to report the pet lost for, or `'found'`. */
type LostChange = number | 'found';

export interface LostPet {
  /** Reported lost, and the report has not expired. */
  isLost: boolean;
  /** Either change is being sent, from whichever screen. */
  pending: boolean;
  /** The one being sent reports the pet lost. */
  reporting: boolean;
  /** Why this component's last change failed, with `inlineErrors`. */
  error: string | null;
  /** Ask first, then report the pet lost for `ttlHours`. */
  confirmReportLost: (ttlHours?: number) => void;
  markFound: () => void;
}

/**
 * Reporting a pet lost, which shows its exact location to anyone, on the public
 * Lost & Found map (unless its sharing is private), and marking it as found: the same on every
 * screen that shows the pet. A failure is said in a dialog, unless the caller
 * has room to show `error` itself (`inlineErrors`).
 */
export function useLostPet(
  device: Device,
  now: number,
  { inlineErrors = false }: { inlineErrors?: boolean } = {},
): LostPet {
  const { api } = useServices();
  const queryClient = useQueryClient();
  const { id, name } = device;
  const mutationKey = mutationKeys.lost(id);

  const failureOf = (change: LostChange) =>
    change === 'found'
      ? `Could not mark ${name} as found`
      : `Could not report ${name} as lost`;

  const { mutate, error, variables } = useMutation({
    mutationKey,
    mutationFn: (change: LostChange) =>
      change === 'found'
        ? api.clearLost(id)
        : api.markLost(id, { ttl_hours: change }),
    onSuccess: updated =>
      applyWsEvent(queryClient, { type: 'device_updated', device: updated }),
    onError: (failure, change) => {
      if (!inlineErrors) {
        alertFailure(failureOf(change), failure);
      }
    },
  });

  const sending = useMutationState({
    filters: { mutationKey, status: 'pending' },
    select: mutation => mutation.state.variables as LostChange,
  }).at(-1);

  const change = (next: LostChange) => {
    // One change at a time, whichever screen it comes from.
    if (queryClient.isMutating({ mutationKey }) === 0) {
      mutate(next);
    }
  };

  const confirmReportLost = (ttlHours: number = LOST_TTL_DEFAULT_HOURS) => {
    const audience =
      device.map_visibility === 'private'
        ? `${name}'s sharing is Private, so it will not appear on any public map, not even while reported lost.`
        : `For the next ${ttlHours} hours, anyone will see ${name}'s exact location on the public Lost & Found map, even without an account, so they can help find it.`;
    Alert.alert(
      `Report ${name} as lost?`,
      `${audience} Its collar switches to Live tracking. You can mark ${name} as found at any time.`,
      [
        { text: 'Cancel', style: 'cancel' },
        {
          text: 'Report Lost',
          style: 'destructive',
          onPress: () => change(ttlHours),
        },
      ],
    );
  };

  return {
    isLost: isDeviceLost(device, now),
    pending: sending !== undefined,
    reporting: sending !== undefined && sending !== 'found',
    error:
      inlineErrors && error !== null && variables !== undefined
        ? `${failureOf(variables)}: ${describeError(error)}`
        : null,
    confirmReportLost,
    markFound: () => change('found'),
  };
}
