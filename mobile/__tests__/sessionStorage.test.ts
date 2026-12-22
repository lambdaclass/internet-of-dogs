import * as Keychain from 'react-native-keychain';

import {
  clearPushTokenId,
  clearToken,
  loadPushTokenId,
  loadToken,
  PUSH_TOKEN_SERVICE,
  savePushTokenId,
  saveToken,
  SESSION_SERVICE,
} from '../src/api/sessionStorage';

const TOKEN = `pts_${'ab'.repeat(32)}`;
const mocked = Keychain as jest.Mocked<typeof Keychain> & {
  __resetMockKeychain(): void;
};

beforeEach(() => {
  mocked.__resetMockKeychain();
  jest.clearAllMocks();
});

it('saves, loads and clears the token under its own service', async () => {
  await expect(loadToken()).resolves.toBeNull();

  await saveToken(TOKEN);
  expect(mocked.setGenericPassword).toHaveBeenCalledWith('session', TOKEN, {
    service: SESSION_SERVICE,
    accessible: Keychain.ACCESSIBLE.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
  });
  await expect(loadToken()).resolves.toBe(TOKEN);
  expect(mocked.getGenericPassword).toHaveBeenCalledWith({
    service: SESSION_SERVICE,
  });

  await clearToken();
  expect(mocked.resetGenericPassword).toHaveBeenCalledWith({
    service: SESSION_SERVICE,
  });
  await expect(loadToken()).resolves.toBeNull();
});

it('never saves anything but a session token', async () => {
  for (const value of ['', `ptm_${'ab'.repeat(32)}`, `${TOKEN} `, 'pts_x']) {
    await expect(saveToken(value)).rejects.toThrow('Not a session token');
  }
  expect(mocked.setGenericPassword).not.toHaveBeenCalled();
});

it('ignores a stored value that is not a session token', async () => {
  await Keychain.setGenericPassword('session', 'garbage', {
    service: SESSION_SERVICE,
  });
  await expect(loadToken()).resolves.toBeNull();
});

it('a Keychain read failure counts as no session', async () => {
  const warn = jest.spyOn(console, 'warn').mockImplementation(() => {});
  mocked.getGenericPassword.mockRejectedValueOnce(
    new Error('User interaction is not allowed'),
  );
  await expect(loadToken()).resolves.toBeNull();
  expect(warn).toHaveBeenCalled();
  warn.mockRestore();
});

it('a refused write is an error', async () => {
  mocked.setGenericPassword.mockResolvedValueOnce(false);
  await expect(saveToken(TOKEN)).rejects.toThrow(
    'The session could not be stored',
  );
});

it('keeps the push token id next to the session, not in its place', async () => {
  const id = '0b6f1c52-5a7e-4c1b-9d55-2f7a4a1c9e10';
  await saveToken(TOKEN);
  await expect(loadPushTokenId()).resolves.toBeNull();

  await savePushTokenId(id);
  await expect(loadPushTokenId()).resolves.toBe(id);
  await expect(loadToken()).resolves.toBe(TOKEN);

  await clearPushTokenId();
  await expect(loadPushTokenId()).resolves.toBeNull();
  await expect(loadToken()).resolves.toBe(TOKEN);
});

it('ignores a push token id that is not one, and reports a refused write', async () => {
  await Keychain.setGenericPassword('push-token-id', '../devices', {
    service: PUSH_TOKEN_SERVICE,
  });
  await expect(loadPushTokenId()).resolves.toBeNull();

  mocked.setGenericPassword.mockResolvedValueOnce(false);
  await expect(savePushTokenId('x')).rejects.toThrow('could not be stored');
});
