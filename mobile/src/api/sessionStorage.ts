/**
 * Persistence of the owner's `pts_...` session token in the platform's
 * secure storage (iOS Keychain, Android Keystore-backed storage) through
 * `react-native-keychain`. Nothing else about the session is stored: the
 * owner is fetched again with `GET /api/v1/auth/me` on start.
 */

import * as Keychain from 'react-native-keychain';

/** The Keychain service (iOS) / storage key (Android) of the session token. */
export const SESSION_SERVICE = 'org.internetofdogs.session';

const SESSION_ACCOUNT = 'session';

/** Only well-formed session tokens are ever loaded or saved. */
export const SESSION_TOKEN_PATTERN = /^pts_[0-9a-f]{64}$/;

export interface SessionStorage {
  /** The stored token, or `null` when there is none (or it is not a session token). */
  loadToken(): Promise<string | null>;
  saveToken(token: string): Promise<void>;
  clearToken(): Promise<void>;
}

/** Read the stored token. A storage failure counts as "no session". */
export async function loadToken(): Promise<string | null> {
  try {
    const credentials = await Keychain.getGenericPassword({
      service: SESSION_SERVICE,
    });
    if (credentials === false) {
      return null;
    }
    return SESSION_TOKEN_PATTERN.test(credentials.password)
      ? credentials.password
      : null;
  } catch (error) {
    console.warn('Could not read the stored session', error);
    return null;
  }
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

/** The app's session storage. */
export const sessionStorage: SessionStorage = {
  loadToken,
  saveToken,
  clearToken,
};
