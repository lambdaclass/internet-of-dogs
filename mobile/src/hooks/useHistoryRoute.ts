import { skipToken, useQuery } from '@tanstack/react-query';
import { useStore } from 'zustand';

import { historyQuery } from '../api/queries';
import type { Uuid } from '../domain/types';
import { useServices } from '../services';

/**
 * The route being replayed: the fixes of `deviceId` in the map store's
 * history range, oldest first. Nothing is requested for `null`.
 */
export function useHistoryRoute(deviceId: Uuid | null) {
  const { api, mapStore } = useServices();
  const range = useStore(mapStore, state => state.historyRange);
  const to = useStore(mapStore, state => state.historyTo);
  const query = historyQuery(api, deviceId ?? '', range, to);
  return useQuery({
    ...query,
    queryFn: deviceId === null ? skipToken : query.queryFn,
  });
}
