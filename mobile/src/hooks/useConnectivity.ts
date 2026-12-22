import { useEffect, useSyncExternalStore } from 'react';
import { onlineManager } from '@tanstack/react-query';

import { useServices } from '../services';

/**
 * Keeps the online state current, and loads the account once back online when
 * the app started without a connection (queries go on by themselves). Used
 * once, above the navigator.
 */
export function useConnectivity(): void {
  const { connectivity, authStore } = useServices();

  useEffect(() => connectivity.start(), [connectivity]);

  useEffect(
    () =>
      onlineManager.subscribe(online => {
        const { status, owner, verifySession } = authStore.getState();
        if (online && status === 'authenticated' && owner === null) {
          verifySession();
        }
      }),
    [authStore],
  );
}

const isOnline = () => onlineManager.isOnline();

/** Whether the server can be reached (`../api/connectivity.ts`). */
export function useIsOnline(): boolean {
  return useSyncExternalStore(onlineManager.subscribe, isOnline);
}
