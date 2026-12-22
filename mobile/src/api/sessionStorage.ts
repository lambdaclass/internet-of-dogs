/**
 * Persistence of the owner's `pts_...` session token in the platform's
 * secure storage (iOS Keychain, Android Keystore-backed storage) through
 * `react-native-keychain`, and next to it the id of the push token that was
 * registered with that session, so signing out can delete it after a
 * restart too. Nothing else about the session is stored: the owner is
 * fetched again with `GET /api/v1/auth/me` on start.
 */

import * as Keychain from 'react-native-keychain';

import type { Uuid } from '../domain/types';

/** The Keychain service (iOS) / storage key (Android) of the session token. */
export const SESSION_SERVICE = 'org.internetofdogs.session';
/** The same, of the registered push token's id. */
export const PUSH_TOKEN_SERVICE = 'org.internetofdogs.push-token';

const SESSION_ACCOUNT = 'session';
const PUSH_TOKEN_ACCOUNT = 'push-token-id';

/** Only well-formed session tokens are ever loaded or saved. */
export const SESSION_TOKEN_PATTERN = /^pts_[0-9a-f]{64}$/;

export const UUID_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export interface SessionStorage {
  /** The stored token, or `null` when there is none (or it is not a session token). */
  loadToken(): Promise<string | null>;
  saveToken(token: string): Promise<void>;
  clearToken(): Promise<void>;
  /** The id of the push token this install registered, or `null`. */
  loadPushTokenId(): Promise<Uuid | null>;
  savePushTokenId(id: Uuid): Promise<void>;
  clearPushTokenId(): Promise<void>;
}

/** The value stored for `service` if it looks as expected, else `null`. */
async function load(service: string, pattern: RegExp): Promise<string | null> {
  try {
    const credentials = await Keychain.getGenericPassword({ service });
    return credentials !== false && pattern.test(credentials.password)
      ? credentials.password
      : null;
  } catch (error) {
    console.warn(`Could not read ${service}`, error);
    return null;
  }
}

/** Read the stored token. A storage failure counts as "no session". */
export function loadToken(): Promise<string | null> {
  return load(SESSION_SERVICE, SESSION_TOKEN_PATTERN);
}

/**
 * Store the token, readable only on this device once it was unlocked after
 * a restart (so background reconnects work), and never in backups.
 */
export async function saveToken(token: string): Promise<void> {
  if (!SESSION_TOKEN_PATTERN.test(token)) {
    throw new TypeError('Not a session token');
  }
  const saved = await Keychain.setGenericPassword(SESSION_ACCOUNT, token, {
    service: SESSION_SERVICE,
    accessible: Keychain.ACCESSIBLE.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
  });
  if (saved === false) {
    throw new Error('The session could not be stored');
  }
}

/** Forget the stored token. */
export async function clearToken(): Promise<void> {
  await Keychain.resetGenericPassword({ service: SESSION_SERVICE });
}

export function loadPushTokenId(): Promise<Uuid | null> {
  return load(PUSH_TOKEN_SERVICE, UUID_PATTERN);
}

export async function savePushTokenId(id: Uuid): Promise<void> {
  const saved = await Keychain.setGenericPassword(PUSH_TOKEN_ACCOUNT, id, {
    service: PUSH_TOKEN_SERVICE,
    accessible: Keychain.ACCESSIBLE.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
  });
  if (saved === false) {
    throw new Error('The push token id could not be stored');
  }
}

export async function clearPushTokenId(): Promise<void> {
  await Keychain.resetGenericPassword({ service: PUSH_TOKEN_SERVICE });
}

/** The app's session storage. */
export const sessionStorage: SessionStorage = {
  loadToken,
  saveToken,
  clearToken,
  loadPushTokenId,
  savePushTokenId,
  clearPushTokenId,
};
