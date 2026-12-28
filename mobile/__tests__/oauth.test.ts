import {
  codeChallengeS256,
  createPkcePair,
  describeAuthError,
  MOBILE_OAUTH_REDIRECT_URL,
  mobileOAuthStartUrl,
  parseOAuthCallback,
} from '../src/api/oauth';
import { CODE_CHALLENGE, CODE_VERIFIER } from '../test-utils/services';

// Node.js has it; React Native's types do not.
declare const crypto: { getRandomValues(array: Uint8Array): Uint8Array };

const CODE = `ptm_${'0f'.repeat(32)}`;

describe('mobileOAuthStartUrl', () => {
  it('starts a mobile sign-in on the API', () => {
    const query = `return_to=mobile&code_challenge=${CODE_CHALLENGE}&code_challenge_method=S256`;
    expect(
      mobileOAuthStartUrl('http://10.0.2.2:8080', 'google', CODE_CHALLENGE),
    ).toBe(`http://10.0.2.2:8080/api/v1/auth/oauth/google/start?${query}`);
    expect(
      mobileOAuthStartUrl('https://api.example.com/', 'apple', CODE_CHALLENGE),
    ).toBe(`https://api.example.com/api/v1/auth/oauth/apple/start?${query}`);
  });
});

describe('PKCE', () => {
  // What the backend accepts (`OAuth.Pkce.validate_code_challenge/2`).
  const BASE64URL_43 = /^[A-Za-z0-9_-]{43}$/;

  it('computes the S256 challenge of RFC 7636, Appendix B', () => {
    expect(codeChallengeS256(CODE_VERIFIER)).toBe(CODE_CHALLENGE);
  });

  it('makes a new 32-byte verifier and its challenge every time', () => {
    const pairs = Array.from({ length: 50 }, createPkcePair);
    for (const { codeVerifier, codeChallenge } of pairs) {
      expect(codeVerifier).toMatch(BASE64URL_43);
      expect(codeChallenge).toMatch(BASE64URL_43);
      expect(codeChallenge).toBe(codeChallengeS256(codeVerifier));
    }
    expect(new Set(pairs.map(pair => pair.codeVerifier)).size).toBe(50);
  });

  it('takes the verifier from the secure generator, all 32 bytes of it', () => {
    const random = jest
      .spyOn(crypto, 'getRandomValues')
      .mockImplementationOnce(array => {
        // The bytes of the RFC's verifier.
        array.set([
          116, 24, 223, 180, 151, 153, 224, 37, 79, 250, 96, 125, 216, 173, 187,
          186, 22, 212, 37, 77, 105, 214, 191, 240, 91, 88, 5, 88, 83, 132, 141,
          121,
        ]);
        return array;
      });
    expect(createPkcePair()).toEqual({
      codeVerifier: CODE_VERIFIER,
      codeChallenge: CODE_CHALLENGE,
    });
    expect(random).toHaveBeenCalledTimes(1);
    random.mockRestore();
  });

  it('fails rather than sign in without a secure generator', () => {
    const random = jest
      .spyOn(crypto, 'getRandomValues')
      .mockImplementationOnce(() => {
        throw new Error('no entropy');
      });
    expect(createPkcePair).toThrow('no entropy');
    random.mockRestore();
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
