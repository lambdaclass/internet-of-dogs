import { useEffect } from 'react';
import { useStore } from 'zustand';

import { showPetOnMap } from '../navigation/navigationRef';
import { useServices } from '../services';

/**
 * Keeps push notifications in step with the app: this install is registered
 * while somebody is signed in, and a tapped alert opens its pet on the map.
 * Used once, above the navigator. (Signing out removes the registration:
 * `authStore.signOut`.)
 */
export function usePushNotifications(): void {
  const { push, authStore, mapStore, appState } = useServices();
  const signedIn = useStore(
    authStore,
    state => state.status === 'authenticated',
  );

  useEffect(
    () => push.onTap(deviceId => showPetOnMap(mapStore, deviceId)),
    [push, mapStore],
  );

  useEffect(() => {
    if (!signedIn) {
      push.reset();
      return;
    }
    push.register();
    const subscription = appState.addEventListener('change', state => {
      if (state === 'active') {
        push.refresh();
      }
    });
    return () => subscription.remove();
  }, [push, appState, signedIn]);
}
