/**
 * The owner's session: restored from secure storage on start, created by a
 * Google or Apple sign-in (through the system browser and the backend's
 * mobile code exchange), a demo login or a development session, and ended
 * by signing out or by any `401` to a request that carried it. The owner's
 * data saved on the phone goes with it.
 *
 * The store is created with its dependencies (`createAuthStore`), so tests
 * pass fakes; the app uses `getAppServices().authStore` (`../services`).
 */

import type { Persister } from '@tanstack/react-query-persist-client';
import { createStore, type StoreApi } from 'zustand/vanilla';

import { ApiError, describeError, type ApiClient } from '../api/client';
import type { Api } from '../api/endpoints';
import {
  createPkcePair,
  describeAuthError,
  MOBILE_OAUTH_REDIRECT_URL,
  mobileOAuthStartUrl,
  parseOAuthCallback,
  providerDisplayName,
} from '../api/oauth';
import type { PushNotifications } from '../api/pushNotifications';
import type { SessionStorage } from '../api/sessionStorage';
import type {
  AuthProviderName,
  Owner,
  ProfilePatch,
  SessionResponse,
} from '../domain/types';

export type AuthStatus = 'loading' | 'unauthenticated' | 'authenticated';

/** Which sign-in is in progress, for the sign-in screen's spinners. */
export type PendingSignIn = AuthProviderName | 'demo' | 'dev' | 'sign_out';

/** What `openAuth` of `react-native-inappbrowser-reborn` resolves with. */
export type AuthBrowserResult =
  | { type: 'success'; url: string }
  | { type: 'cancel' | 'dismiss' | 'opened' | 'locked' | string };

/** The system-browser sign-in (`InAppBrowser` in the app). */
export interface AuthBrowser {
  isAvailable(): Promise<boolean>;
  openAuth(url: string, redirectUrl: string): Promise<AuthBrowserResult>;
}

export interface AuthDependencies {
  client: Pick<ApiClient, 'baseUrl' | 'setAuthToken' | 'onUnauthorized'>;
  api: Pick<
    Api,
    | 'me'
    | 'patchMe'
    | 'logout'
    | 'demoLogin'
    | 'devSession'
    | 'exchangeMobileOAuthCode'
  >;
  storage: Pick<SessionStorage, 'loadToken' | 'saveToken' | 'clearToken'>;
  browser: AuthBrowser;
  /** Signing out removes the push token while the session can still do it. */
  push: Pick<PushNotifications, 'unregister'>;
  /** The next owner must not find this one's pets on the phone. */
  queryPersister: Pick<Persister, 'removeClient'>;
}

export interface AuthState {
  status: AuthStatus;
  owner: Owner | null;
  /** The `pts_...` token while authenticated (for the WebSocket). */
  token: string | null;
  /** What to show the person about the last failure, if anything. */
  error: string | null;
  pending: PendingSignIn | null;

  /** Restore the stored session (once, on start). */
  bootstrap(): Promise<void>;
  signInWithOAuth(provider: AuthProviderName): Promise<void>;
  signInWithDemo(email: string): Promise<void>;
  signInWithDev(email: string, displayName?: string): Promise<void>;
  signOut(): Promise<void>;
  /**
   * Check the session with `GET /api/v1/auth/me` (after the WebSocket was
   * refused, or to retry loading the owner). Resolves `true` when it is
   * still valid; a `401` signs out through the client's `401` hook.
   */
  verifySession(): Promise<boolean>;
  /** Change the owner's profile. Rejects with the `ApiError` of a refusal. */
  updateProfile(patch: ProfilePatch): Promise<void>;
  clearError(): void;
}

export type AuthStore = StoreApi<AuthState>;

export const SESSION_EXPIRED_MESSAGE =
  'Your session has expired. Please sign in again.';

export function createAuthStore(deps: AuthDependencies): AuthStore {
  const { client, api, storage, browser, push, queryPersister } = deps;

  /** Forget what the phone stores of a session. Never rejects. */
  async function clearStored(): Promise<void> {
    const results = await Promise.allSettled([
      storage.clearToken(),
      queryPersister.removeClient(),
    ]);
    for (const result of results) {
      if (result.status === 'rejected') {
        console.warn('Could not clear the stored session', result.reason);
      }
    }
  }

  const store = createStore<AuthState>()((set, get) => {
    const signedOut = (error: string | null = null): Partial<AuthState> => ({
      status: 'unauthenticated',
      owner: null,
      token: null,
      pending: null,
      error,
    });

    /** Store the new session and switch to it. */
    async function startSession(session: SessionResponse): Promise<void> {
      client.setAuthToken(session.session_token);
      try {
        await storage.saveToken(session.session_token);
      } catch (error) {
        // Still signed in for this run; only the restart restore is lost.
        console.warn('Could not store the session', error);
      }
      set({
        status: 'authenticated',
        owner: session.owner,
        token: session.session_token,
        pending: null,
        error: null,
      });
    }

    async function runSignIn(
      pending: PendingSignIn,
      fallback: string,
      signIn: () => Promise<SessionResponse | null>,
    ): Promise<void> {
      if (get().pending !== null) {
        return;
      }
      set({ pending, error: null });
      try {
        const session = await signIn();
        if (session === null) {
          set({ pending: null });
          return;
        }
        await startSession(session);
      } catch (error) {
        set({ pending: null, error: describeError(error, fallback) });
      }
    }

    async function forget(): Promise<void> {
      client.setAuthToken(null);
      await clearStored();
    }

    return {
      status: 'loading',
      owner: null,
      token: null,
      error: null,
      pending: null,

      bootstrap: async () => {
        set({ status: 'loading', error: null });
        const token = await storage.loadToken();
        if (token === null) {
          // Pets saved by a session that is gone, if any.
          await clearStored();
          set(signedOut());
          return;
        }
        client.setAuthToken(token);
        try {
          const { owner } = await api.me();
          set({ status: 'authenticated', owner, token, error: null });
        } catch (error) {
          if (error instanceof ApiError && error.isUnauthorized) {
            // The client's 401 hook has signed out already; make sure.
            await forget();
            set(signedOut(SESSION_EXPIRED_MESSAGE));
            return;
          }
          // Offline or a server error: keep the session, the owner loads
          // later (`verifySession`).
          set({
            status: 'authenticated',
            owner: null,
            token,
            error: describeError(error, 'Could not load your account.'),
          });
        }
      },

      signInWithOAuth: provider =>
        runSignIn(
          provider,
          `Sign in with ${providerDisplayName(provider)} failed.`,
          async () => {
            if (!(await browser.isAvailable())) {
              throw new Error('No browser is available for signing in.');
            }
            // The verifier stays in this closure: another app that gets the
            // redirect has the code, but cannot exchange it.
            const { codeVerifier, codeChallenge } = createPkcePair();
            const result = await browser.openAuth(
              mobileOAuthStartUrl(client.baseUrl, provider, codeChallenge),
              MOBILE_OAUTH_REDIRECT_URL,
            );
            if (result.type !== 'success' || !('url' in result)) {
              // Closed by the person: nothing to report.
              return null;
            }
            const callback = parseOAuthCallback(result.url);
            switch (callback.kind) {
              case 'code':
                return api.exchangeMobileOAuthCode({
                  code: callback.code,
                  code_verifier: codeVerifier,
                });
              case 'error': {
                const message = describeAuthError(callback.error, provider);
                if (message === null) {
                  return null;
                }
                throw new Error(message);
              }
              case 'invalid':
                throw new Error(
                  `Sign in with ${providerDisplayName(
                    provider,
                  )} returned an unexpected answer.`,
                );
            }
          },
        ),

      signInWithDemo: email =>
        runSignIn('demo', 'Demo sign-in failed.', () =>
          api.demoLogin({ email }),
        ),

      signInWithDev: (email, displayName) =>
        runSignIn('dev', 'Development sign-in failed.', () => {
          const name = displayName?.trim();
          return api.devSession({
            email: email.trim(),
            ...(name ? { display_name: name } : {}),
          });
        }),

      signOut: async () => {
        if (get().status !== 'authenticated') {
          return;
        }
        set({ pending: 'sign_out', error: null });
        // Before the session ends: this phone must stop getting its alerts.
        await push.unregister();
        try {
          // Ends the session on the server; offline it simply expires.
          await api.logout();
        } catch {
          // Signing out locally must always work.
        }
        await forget();
        set(signedOut());
      },

      verifySession: async () => {
        if (get().status !== 'authenticated') {
          return false;
        }
        try {
          const { owner } = await api.me();
          set({ owner, error: null });
          return true;
        } catch (error) {
          if (!(error instanceof ApiError && error.isUnauthorized)) {
            set({
              error: describeError(error, 'Could not load your account.'),
            });
          }
          return false;
        }
      },

      updateProfile: async patch => {
        const { token } = get();
        const { owner } = await api.patchMe(patch);
        // Not into another session, or none.
        if (get().token === token) {
          set({ owner });
        }
      },

      clearError: () => set({ error: null }),
    };
  });

  // Any 401 to a request that carried the current token: the session is
  // gone (expired, revoked by an admin, signed out elsewhere).
  // Signs out at once (the next render shows the sign-in screen); what the
  // phone stores is cleared in the background.
  client.onUnauthorized(() => {
    if (store.getState().status === 'unauthenticated') {
      return;
    }
    client.setAuthToken(null);
    store.setState({
      status: 'unauthenticated',
      owner: null,
      token: null,
      pending: null,
      error: SESSION_EXPIRED_MESSAGE,
    });
    clearStored();
  });

  return store;
}
