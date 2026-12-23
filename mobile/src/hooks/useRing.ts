import { useMemo } from 'react';
import {
  useMutation,
  useMutationState,
  useQueryClient,
  type MutationState,
} from '@tanstack/react-query';

import { ApiError } from '../api/client';
import { mutationKeys } from '../api/queryKeys';
import { applyWsEvent } from '../api/wsCacheSync';
import { RING_COOLDOWN_SECONDS } from '../domain/limits';
import { RING_QUEUED_TEXT, ringReadyAt } from '../domain/pets';
import type { Device } from '../domain/types';
import { useServices } from '../services';
import { alertFailure } from '../ui/alertFailure';
import { useSecondsUntil } from './useSecondsUntil';

interface RingResult {
  /** `false`: the server refused it, as an earlier request still cools down. */
  accepted: boolean;
  /** When the collar can be asked again (epoch ms, on this phone's clock). */
  readyAt: number;
}

export interface Ring {
  /** Ask the collar to ring. */
  request: () => void;
  sending: boolean;
  /** Until the collar can be asked again; `0` when it can. */
  secondsLeft: number;
  /** What became of the request, while it cools down. */
  status: string | null;
}

const inSeconds = (seconds: number) => Date.now() + seconds * 1000;

/** Asking a collar to ring: the same state on every screen that shows the pet. */
export function useRing({ id, name, ring_requested_at }: Device): Ring {
  const { api } = useServices();
  const queryClient = useQueryClient();
  const mutationKey = mutationKeys.ring(id);

  const { mutate } = useMutation({
    mutationKey,
    mutationFn: async (): Promise<RingResult> => {
      try {
        const { device, cooldown_seconds } = await api.ringDevice(id);
        applyWsEvent(queryClient, { type: 'device_updated', device });
        return { accepted: true, readyAt: inSeconds(cooldown_seconds) };
      } catch (error) {
        if (error instanceof ApiError && error.status === 429) {
          const wait = error.retryAfterSeconds ?? RING_COOLDOWN_SECONDS;
          return { accepted: false, readyAt: inSeconds(wait) };
        }
        throw error;
      }
    },
    onError: error =>
      alertFailure(`Could not request a ring for ${name}`, error),
  });

  const last = useMutationState<MutationState<RingResult>>({
    filters: { mutationKey },
  }).at(-1);

  // The server's time covers requests from elsewhere, such as the web
  // dashboard. For our own the reply does, even if this clock is wrong.
  const requestedReadyAt = useMemo(
    () => ringReadyAt(ring_requested_at),
    [ring_requested_at],
  );
  const secondsLeft = useSecondsUntil(
    Math.max(requestedReadyAt, last?.data?.readyAt ?? 0),
  );

  return {
    request: () => mutate(),
    sending: last?.status === 'pending',
    secondsLeft,
    status:
      secondsLeft === 0
        ? null
        : last?.data?.accepted === false && last.data.readyAt > Date.now()
        ? `A ring was already requested for ${name}`
        : RING_QUEUED_TEXT,
  };
}
