/**
 * Sign in with Google and Apple from the app: the backend's OAuth flow runs
 * in the system browser (ASWebAuthenticationSession on iOS, Chrome Custom
 * Tabs on Android), started with `return_to=mobile`. Instead of the web
 * dashboard's `pt_session` cookie, the backend then redirects to
 * `internetofdogs://auth/callback?code=ptm_...` with a single-use code
 * (2 minutes) that `api.exchangeMobileOAuthCode` trades for a session, or to
 * `internetofdogs://auth/callback?auth_error=<code>` when the sign-in failed
 * (`backend/lib/internet_of_dogs/oauth/mobile_code.ex`).
 *
 * On Android any app can declare that scheme and receive the redirect, so the
 * code alone is not enough to sign in (PKCE, RFC 7636): the app starts the
 * sign-in with the challenge of a random verifier, keeps the verifier in
 * memory, and only sends it to the backend together with the code.
 */

// Hermes has no `crypto.getRandomValues`: this adds the phone's secure
// generator (SecRandomCopyBytes, SecureRandom), which `randomBytes` uses.
import 'react-native-get-random-values';

import { sha256 } from '@noble/hashes/sha2.js';
import { randomBytes, utf8ToBytes } from '@noble/hashes/utils.js';

import type { AuthErrorCode, AuthProviderName } from '../domain/types';

// Hermes and Node.js have it; React Native's types do not.
declare const btoa: (binary: string) => string;

/** The redirect the backend ends a mobile sign-in with (scheme registered by the app). */
export const MOBILE_OAUTH_REDIRECT_URL = 'internetofdogs://auth/callback';

/** The `return_to` that makes the backend hand the sign-in over to the app. */
export const MOBILE_RETURN_TO = 'mobile';

const AUTH_ERROR_CODES: readonly AuthErrorCode[] = [
  'cancelled',
  'invalid_state',
  'unverified_email',
  'provider_error',
  'account_conflict',
];

const MOBILE_CODE = /^ptm_[0-9a-f]{64}$/;

/** The secret of one sign-in, and what the backend may know of it beforehand. */
export interface PkcePair {
  /** 32 random bytes as base64url (43 characters). Only sent with the code. */
  codeVerifier: string;
  /** `BASE64URL(SHA256(codeVerifier))`, sent when the sign-in starts. */
  codeChallenge: string;
}

function base64Url(bytes: Uint8Array): string {
  return btoa(String.fromCharCode(...bytes))
    .replace(/\+/g, '-')
    .replace(/\//g, '_')
    .replace(/[=]+$/, '');
}

/** The S256 challenge of a verifier (RFC 7636, section 4.2). */
export function codeChallengeS256(codeVerifier: string): string {
  return base64Url(sha256(utf8ToBytes(codeVerifier)));
}

/** A new verifier and its challenge: one pair per sign-in, never stored. */
export function createPkcePair(): PkcePair {
  const codeVerifier = base64Url(randomBytes(32));
  return { codeVerifier, codeChallenge: codeChallengeS256(codeVerifier) };
}

/** The URL that starts a mobile sign-in with `provider` (opened in the system browser). */
export function mobileOAuthStartUrl(
  apiBaseUrl: string,
  provider: AuthProviderName,
  codeChallenge: string,
): string {
  const base = apiBaseUrl.replace(/\/+$/, '');
  return (
    `${base}/api/v1/auth/oauth/${encodeURIComponent(provider)}/start` +
    `?return_to=${MOBILE_RETURN_TO}` +
    `&code_challenge=${encodeURIComponent(codeChallenge)}` +
    '&code_challenge_method=S256'
  );
}

/** What the backend's redirect to the app says. */
export type OAuthCallback =
  | { kind: 'code'; code: string }
  | { kind: 'error'; error: AuthErrorCode }
  /** Not our callback, or neither a well-formed code nor a known error. */
  | { kind: 'invalid' };

function queryParams(query: string): Map<string, string> {
  const params = new Map<string, string>();
  for (const pair of query.split('&')) {
    if (pair === '') {
      continue;
    }
    const separator = pair.indexOf('=');
    const rawKey = separator === -1 ? pair : pair.slice(0, separator);
    const rawValue = separator === -1 ? '' : pair.slice(separator + 1);
    try {
      const key = decodeURIComponent(rawKey.replace(/\+/g, ' '));
      const value = decodeURIComponent(rawValue.replace(/\+/g, ' '));
      // The first value of a repeated parameter wins, like the backend.
      if (!params.has(key)) {
        params.set(key, value);
      }
    } catch {
      // A malformed escape: ignore the pair.
    }
  }
  return params;
}

/**
 * Parse the URL the system browser was redirected to. Only
 * `internetofdogs://auth/callback` counts (React Native's `URL` cannot parse
 * a custom scheme's query reliably, so this splits it by hand); a fragment
 * is ignored.
 */
export function parseOAuthCallback(url: string): OAuthCallback {
  const withoutFragment = url.split('#', 1)[0] ?? '';
  const queryStart = withoutFragment.indexOf('?');
  const target =
    queryStart === -1 ? withoutFragment : withoutFragment.slice(0, queryStart);
  if (target.toLowerCase() !== MOBILE_OAUTH_REDIRECT_URL) {
    return { kind: 'invalid' };
  }
  const params = queryParams(
    queryStart === -1 ? '' : withoutFragment.slice(queryStart + 1),
  );
  const error = params.get('auth_error');
  if (error !== undefined) {
    const known = AUTH_ERROR_CODES.find(code => code === error);
    return { kind: 'error', error: known ?? 'provider_error' };
  }
  const code = params.get('code');
  if (code !== undefined && MOBILE_CODE.test(code)) {
    return { kind: 'code', code };
  }
  return { kind: 'invalid' };
}

const PROVIDER_NAMES: Record<AuthProviderName, string> = {
  google: 'Google',
  apple: 'Apple',
};

export function providerDisplayName(provider: AuthProviderName): string {
  return PROVIDER_NAMES[provider];
}

/**
 * What to tell the person about a failed sign-in, or `null` when there is
 * nothing to say (they cancelled it themselves).
 */
export function describeAuthError(
  error: AuthErrorCode,
  provider: AuthProviderName,
): string | null {
  const name = providerDisplayName(provider);
  switch (error) {
    case 'cancelled':
      return null;
    case 'invalid_state':
      return 'The sign-in expired or was already used. Please try again.';
    case 'unverified_email':
      return `Your ${name} account has no verified email address, so it cannot be used to sign in.`;
    case 'account_conflict':
      return `This email address is already linked to a different ${name} account.`;
    case 'provider_error':
      return `Sign in with ${name} failed. Please try again.`;
  }
}
