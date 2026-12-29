import { Platform } from 'react-native';

import {
  config,
  defaultApiBaseUrl,
  DEV_API_BASE_URLS,
  resolveConfig,
  toWsBaseUrl,
} from '../src/config';

// Inlined at transform time by the same Babel plugin as `src/config.ts`.
declare const process: { env: Record<string, string | undefined> };

describe('resolveConfig defaults', () => {
  it('uses localhost:8080 on the iOS Simulator', () => {
    expect(resolveConfig({}, 'ios')).toEqual({
      apiBaseUrl: 'http://localhost:8080',
      wsBaseUrl: 'ws://localhost:8080',
      googleMapsApiKey: null,
      expoProjectId: null,
      apiBaseUrlSource: 'default',
    });
  });

  it('uses 10.0.2.2:8080 (host loopback) on the Android Emulator', () => {
    expect(resolveConfig({}, 'android')).toEqual({
      apiBaseUrl: 'http://10.0.2.2:8080',
      wsBaseUrl: 'ws://10.0.2.2:8080',
      googleMapsApiKey: null,
      expoProjectId: null,
      apiBaseUrlSource: 'default',
    });
  });

  it('treats blank variables as unset', () => {
    expect(
      resolveConfig(
        {
          API_BASE_URL: '  ',
          WS_BASE_URL: '',
          GOOGLE_MAPS_API_KEY: ' ',
          EXPO_PROJECT_ID: ' ',
        },
        'android',
      ),
    ).toEqual(resolveConfig({}, 'android'));
  });

  it('falls back to the iOS default on other platforms', () => {
    expect(defaultApiBaseUrl('web')).toBe(DEV_API_BASE_URLS.ios);
  });
});

describe('resolveConfig overrides', () => {
  it('takes API_BASE_URL and derives wss:// from https://', () => {
    expect(
      resolveConfig({ API_BASE_URL: 'https://api.example.com/' }, 'ios'),
    ).toMatchObject({
      apiBaseUrl: 'https://api.example.com',
      wsBaseUrl: 'wss://api.example.com',
      apiBaseUrlSource: 'env',
    });
  });

  it('keeps a path prefix and the port', () => {
    expect(
      resolveConfig(
        { API_BASE_URL: 'http://192.168.1.20:8080/iod//' },
        'android',
      ),
    ).toMatchObject({
      apiBaseUrl: 'http://192.168.1.20:8080/iod',
      wsBaseUrl: 'ws://192.168.1.20:8080/iod',
    });
  });

  it('takes WS_BASE_URL over the derived one', () => {
    expect(
      resolveConfig(
        {
          API_BASE_URL: 'https://api.example.com',
          WS_BASE_URL: 'wss://live.example.com/',
        },
        'ios',
      ).wsBaseUrl,
    ).toBe('wss://live.example.com');
  });

  it('takes GOOGLE_MAPS_API_KEY, trimmed', () => {
    expect(
      resolveConfig({ GOOGLE_MAPS_API_KEY: ' AIzaTestKey ' }, 'android')
        .googleMapsApiKey,
    ).toBe('AIzaTestKey');
  });

  it('takes EXPO_PROJECT_ID, trimmed', () => {
    expect(
      resolveConfig(
        { EXPO_PROJECT_ID: ' 3f2504e0-4f89-41d3-9a0c-0305e82c3301\n' },
        'ios',
      ).expoProjectId,
    ).toBe('3f2504e0-4f89-41d3-9a0c-0305e82c3301');
  });

  it.each([
    ['API_BASE_URL', { API_BASE_URL: 'api.example.com' }],
    ['API_BASE_URL', { API_BASE_URL: 'ftp://api.example.com' }],
    ['API_BASE_URL', { API_BASE_URL: 'ws://api.example.com' }],
    ['API_BASE_URL', { API_BASE_URL: 'https://api.example.com/?x=1' }],
    ['API_BASE_URL', { API_BASE_URL: 'https://' }],
    ['WS_BASE_URL', { WS_BASE_URL: 'https://api.example.com' }],
    ['EXPO_PROJECT_ID', { EXPO_PROJECT_ID: '@owner/internet-of-dogs' }],
    ['EXPO_PROJECT_ID', { EXPO_PROJECT_ID: '3f2504e0-4f89-41d3-9a0c' }],
  ])('rejects an invalid %s (%j)', (name, env) => {
    expect(() => resolveConfig(env, 'ios')).toThrow(name);
  });
});

describe('toWsBaseUrl', () => {
  it('maps http to ws and https to wss, keeping the rest', () => {
    expect(toWsBaseUrl('http://localhost:8080')).toBe('ws://localhost:8080');
    expect(toWsBaseUrl('HTTPS://Example.com/x')).toBe('wss://Example.com/x');
  });

  it('rejects non-HTTP URLs', () => {
    expect(() => toWsBaseUrl('ftp://example.com')).toThrow();
  });
});

describe('config', () => {
  it('is resolved for the current platform from the build environment', () => {
    expect(config).toEqual(
      resolveConfig(
        {
          API_BASE_URL: process.env.API_BASE_URL,
          WS_BASE_URL: process.env.WS_BASE_URL,
          GOOGLE_MAPS_API_KEY: process.env.GOOGLE_MAPS_API_KEY,
          EXPO_PROJECT_ID: process.env.EXPO_PROJECT_ID,
        },
        Platform.OS,
      ),
    );
  });
});
