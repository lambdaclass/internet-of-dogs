import { useMutation, useQueryClient } from '@tanstack/react-query';

import { mutationKeys, queryKeys } from '../api/queryKeys';
import { applyWsEvent } from '../api/wsCacheSync';
import type { Device, DevicesResponse } from '../domain/types';
import { useServices } from '../services';
import { alertFailure } from '../ui/alertFailure';

/**
 * Returns the function that marks the pet as a favorite, or no longer as one.
 * Every screen shows the change at once, and the old value again if it fails.
 */
export function useFavorite({ id, name, is_favorite }: Device): () => void {
  const { api } = useServices();
  const queryClient = useQueryClient();
  const mutationKey = mutationKeys.favorite(id);
  const list = { queryKey: queryKeys.devices, exact: true } as const;

  const isListLoading = () =>
    queryClient.getQueryState(queryKeys.devices)?.fetchStatus !== 'idle';
  const show = (favorite: boolean) => {
    const update = (device: Device): Device =>
      device.id === id ? { ...device, is_favorite: favorite } : device;
    queryClient.setQueryData<DevicesResponse>(
      queryKeys.devices,
      data => data && { ...data, devices: data.devices.map(update) },
    );
    queryClient.setQueryData<Device>(
      queryKeys.device(id),
      device => device && update(device),
    );
  };

  const { mutate } = useMutation({
    mutationKey,
    mutationFn: (favorite: boolean) =>
      api.patchFavorite(id, { is_favorite: favorite }),
    onMutate: async favorite => {
      // A list on its way still has the old value: it is asked for again below.
      const interrupted = isListLoading();
      await queryClient.cancelQueries(list);
      show(favorite);
      return { interrupted };
    },
    onSuccess: device =>
      applyWsEvent(queryClient, { type: 'device_updated', device }),
    onError: (error, favorite) => {
      show(!favorite);
      alertFailure(
        favorite
          ? `Could not add ${name} to favorites`
          : `Could not remove ${name} from favorites`,
        error,
      );
    },
    onSettled: (_device, error, _favorite, context) => {
      // After a timeout the server may have saved it all the same.
      if (error !== null || context?.interrupted || isListLoading()) {
        queryClient.invalidateQueries(list);
      }
    },
  });

  return () => {
    // One change at a time, whichever screen it comes from.
    if (queryClient.isMutating({ mutationKey }) === 0) {
      mutate(!is_favorite);
    }
  };
}
