/**
 * Native push notifications: asks the person for permission, creates the
 * Android channels, registers this install's push token with the backend
 * (`POST /api/v1/push/mobile-tokens`) and removes it on sign-out, and turns
 * a tapped notification into the pet it is about.
 *
 * Everything the phone itself does goes through a `PushAdapter`, as signing
 * in does through `AuthBrowser`: tests pass a fake, and the app passes the
 * one in `../services.tsx`.
 */

import { createStore, type StoreApi } from 'zustand/vanilla';

import type {
  AlertPushData,
  AndroidNotificationChannel,
  MobilePlatform,
  Uuid,
} from '../domain/types';
import { describeError } from './client';
import type { Api } from './endpoints';
import { UUID_PATTERN, type SessionStorage } from './sessionStorage';

// The phone's side -----------------------------------------------------------

export type PushPermission = 'granted' | 'denied' | 'undetermined';

export interface PushChannel {
  id: AndroidNotificationChannel;
  /** Shown in Android's notification settings. */
  name: string;
  importance: 'default' | 'high';
}

/** What the app needs from the phone's notification service. */
export interface PushAdapter {
  /** Whether this build can receive push notifications at all. */
  isAvailable(): Promise<boolean>;
  /** Create (or rename) an Android notification channel. */
  createChannel(channel: PushChannel): Promise<void>;
  getPermission(): Promise<PushPermission>;
  /** Show the system's question, if it still can be shown. */
  requestPermission(): Promise<PushPermission>;
  /** This install's `ExponentPushToken[...]`. */
  getToken(): Promise<string>;
  /**
   * Calls `listener` with the `data` of every notification the person taps,
   * including the one that launched the app. Returns the unsubscribe function.
   */
  onTap(listener: (data: unknown) => void): () => void;
}

/** For builds without an `EXPO_PROJECT_ID`, which cannot get a push token. */
export const unavailablePush: PushAdapter = {
  isAvailable: async () => false,
  createChannel: async () => {},
  getPermission: async () => 'undetermined',
  requestPermission: async () => 'undetermined',
  getToken: async () => {
    throw new Error('This build has no push notifications.');
  },
  onTap: () => () => {},
};

/** The channels the backend sends to (`DeliveryWorker.expo_channel_id/1`). */
export const ANDROID_CHANNELS: readonly PushChannel[] = [
  { id: 'geofence_alerts', name: 'Safe zone alerts', importance: 'high' },
  { id: 'battery_alerts', name: 'Battery alerts', importance: 'default' },
];

/** The pet of a tapped alert, or `null` when `data` is not an alert's (`AlertPushData`). */
export function parseTappedAlert(
  data: unknown,
): Pick<AlertPushData, 'device_id'> | null {
  const deviceId = (data as Partial<AlertPushData> | null | undefined)
    ?.device_id;
  return typeof deviceId === 'string' && UUID_PATTERN.test(deviceId)
    ? { device_id: deviceId }
    : null;
}

// Registration ---------------------------------------------------------------

export type PushStatus =
  /** Signed out, or not started yet. */
  'idle' | 'unavailable' | 'registering' | 'registered' | 'denied' | 'error';

export interface PushState {
  status: PushStatus;
  /** Why the last registration failed (`status: 'error'`). */
  error: string | null;
}

/**
 * When to show the system's permission question: `once` = only if the person
 * has not answered it yet, `always` = they asked to try again, `never`.
 */
export type PushPrompt = 'once' | 'always' | 'never';

export interface PushDependencies {
  adapter: PushAdapter;
  api: Pick<Api, 'createMobileToken' | 'deleteMobileToken'>;
  storage: Pick<
    SessionStorage,
    'loadPushTokenId' | 'savePushTokenId' | 'clearPushTokenId'
  >;
  platform: MobilePlatform;
  /** Names this install among the account's tokens. */
  deviceLabel: string | null;
}

export interface PushNotifications {
  store: StoreApi<PushState>;
  /** Register this install for the signed-in account. Never rejects: see `store`. */
  register(prompt?: PushPrompt): Promise<void>;
  /**
   * After a refusal or a failure, check again without asking: the person may
   * be back from the system settings, or online again.
   */
  refresh(): Promise<void>;
  /**
   * Delete the registered token from the backend, while the session is still
   * valid. Best effort: never rejects.
   */
  unregister(): Promise<void>;
  /** Forget the state of a session that ended, without any request. */
  reset(): void;
  /** The pet of every alert notification the person taps. */
  onTap(listener: (deviceId: Uuid) => void): () => void;
}

/** Signing out waits for the deletion, so it gets less than a usual request. */
export const UNREGISTER_TIMEOUT_MS = 5_000;

const IDLE: PushState = { status: 'idle', error: null };

export function createPushNotifications(
  deps: PushDependencies,
): PushNotifications {
  const { adapter, api, storage, platform, deviceLabel } = deps;
  const store = createStore<PushState>()(() => IDLE);

  /** The registration in progress. */
  let running: Promise<void> | null = null;
  /** Its request, once sent: from then on the backend may have the token. */
  let posting: Promise<void> | null = null;
  /** Changes when a session ends, so its registration stops. */
  let session = 0;
  /** Kept here too, in case it could not be stored. */
  let tokenId: Uuid | null = null;

  async function post(token: string): Promise<void> {
    const registered = await api.createMobileToken({
      platform,
      provider: 'expo',
      token,
      device_label: deviceLabel,
    });
    tokenId = registered.id;
    try {
      await storage.savePushTokenId(registered.id);
    } catch (error) {
      // Still deleted when signing out, unless the app restarts before.
      console.warn('Could not store the push token id', error);
    }
  }

  async function run(prompt: PushPrompt): Promise<void> {
    const mine = session;
    const finish = (state: PushState) => {
      if (mine === session) {
        store.setState(state);
      }
    };
    store.setState({ status: 'registering', error: null });
    try {
      if (!(await adapter.isAvailable())) {
        return finish({ status: 'unavailable', error: null });
      }
      // First of all: Android 13 neither asks for the permission nor gives
      // out a token before the app has a channel.
      if (platform === 'android') {
        for (const channel of ANDROID_CHANNELS) {
          await adapter.createChannel(channel);
        }
      }
      let permission = await adapter.getPermission();
      if (
        mine === session &&
        permission !== 'granted' &&
        (prompt === 'always' ||
          (prompt === 'once' && permission === 'undetermined'))
      ) {
        permission = await adapter.requestPermission();
      }
      if (permission !== 'granted') {
        return finish({ status: 'denied', error: null });
      }
      const token = await adapter.getToken();
      if (mine !== session) {
        return;
      }
      posting = post(token);
      await posting;
      finish({ status: 'registered', error: null });
    } catch (error) {
      finish({ status: 'error', error: describeError(error) });
    }
  }

  const register = (prompt: PushPrompt = 'once'): Promise<void> => {
    if (running === null) {
      const mine = run(prompt).finally(() => {
        if (running === mine) {
          running = null;
        }
      });
      running = mine;
    }
    return running;
  };

  const reset = () => {
    session += 1;
    running = null;
    store.setState(IDLE);
  };

  return {
    store,
    register,
    refresh: async () => {
      const { status } = store.getState();
      if (status === 'denied' || status === 'error') {
        await register('never');
      }
    },
    unregister: async () => {
      reset();
      try {
        // Otherwise a token on its way would outlive the session.
        await posting;
      } catch {
        // Not registered.
      }
      const id = tokenId ?? (await storage.loadPushTokenId());
      tokenId = null;
      if (id !== null) {
        await Promise.allSettled([
          api.deleteMobileToken(id, { timeoutMs: UNREGISTER_TIMEOUT_MS }),
          storage.clearPushTokenId(),
        ]);
      }
    },
    reset,
    onTap: listener =>
      adapter.onTap(data => {
        const alert = parseTappedAlert(data);
        if (alert !== null) {
          listener(alert.device_id);
        }
      }),
  };
}
