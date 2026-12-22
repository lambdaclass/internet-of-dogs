import {
  describeAuthError,
  MOBILE_OAUTH_REDIRECT_URL,
  mobileOAuthStartUrl,
  parseOAuthCallback,
} from '../src/api/oauth';

const CODE = `ptm_${'0f'.repeat(32)}`;

describe('mobileOAuthStartUrl', () => {
  it('starts a mobile sign-in on the API', () => {
    expect(mobileOAuthStartUrl('http://10.0.2.2:8080', 'google')).toBe(
      'http://10.0.2.2:8080/api/v1/auth/oauth/google/start?return_to=mobile',
    );
    expect(mobileOAuthStartUrl('https://api.example.com/', 'apple')).toBe(
      'https://api.example.com/api/v1/auth/oauth/apple/start?return_to=mobile',
    );
  });
});

describe('parseOAuthCallback', () => {
  it('reads the code', () => {
    expect(
      parseOAuthCallback(`${MOBILE_OAUTH_REDIRECT_URL}?code=${CODE}`),
    ).toEqual({
      kind: 'code',
      code: CODE,
    });
    // Other parameters and a fragment are ignored; the first code wins.
    expect(
      parseOAuthCallback(
        `${MOBILE_OAUTH_REDIRECT_URL}?x=1&code=${CODE}&code=ptm_other#frag`,
      ),
    ).toEqual({ kind: 'code', code: CODE });
  });

  it('reads auth_error, which wins over a code', () => {
    expect(
      parseOAuthCallback(`${MOBILE_OAUTH_REDIRECT_URL}?auth_error=cancelled`),
    ).toEqual({ kind: 'error', error: 'cancelled' });
    expect(
      parseOAuthCallback(
        `${MOBILE_OAUTH_REDIRECT_URL}?code=${CODE}&auth_error=account_conflict`,
      ),
    ).toEqual({ kind: 'error', error: 'account_conflict' });
    // Unknown codes are a generic provider error.
    expect(
      parseOAuthCallback(
        `${MOBILE_OAUTH_REDIRECT_URL}?auth_error=%3Cscript%3E`,
      ),
    ).toEqual({ kind: 'error', error: 'provider_error' });
  });

  it('refuses other URLs and malformed codes', () => {
    for (const url of [
      '',
      MOBILE_OAUTH_REDIRECT_URL,
      `${MOBILE_OAUTH_REDIRECT_URL}?`,
      `${MOBILE_OAUTH_REDIRECT_URL}?code=`,
      `${MOBILE_OAUTH_REDIRECT_URL}?code=${CODE.toUpperCase()}`,
      `${MOBILE_OAUTH_REDIRECT_URL}?code=pts_${'0f'.repeat(32)}`,
      `${MOBILE_OAUTH_REDIRECT_URL}?code=${CODE}0`,
      `${MOBILE_OAUTH_REDIRECT_URL}?code=%E0%A4%A`,
      `${MOBILE_OAUTH_REDIRECT_URL}/extra?code=${CODE}`,
      `internetofdogs://auth/callbackX?code=${CODE}`,
      `evilapp://auth/callback?code=${CODE}`,
      `https://example.com/?code=${CODE}`,
    ]) {
      expect(parseOAuthCallback(url)).toEqual({ kind: 'invalid' });
    }
  });

  it('accepts an upper-case scheme from the OS', () => {
    expect(
      parseOAuthCallback(`INTERNETOFDOGS://auth/callback?code=${CODE}`),
    ).toEqual({ kind: 'code', code: CODE });
  });
});

describe('describeAuthError', () => {
  it('is silent about a cancelled sign-in', () => {
    expect(describeAuthError('cancelled', 'google')).toBeNull();
  });

  it('names the provider', () => {
    expect(describeAuthError('unverified_email', 'apple')).toBe(
      'Your Apple account has no verified email address, so it cannot be used to sign in.',
    );
    expect(describeAuthError('provider_error', 'google')).toBe(
      'Sign in with Google failed. Please try again.',
    );
  });
});
