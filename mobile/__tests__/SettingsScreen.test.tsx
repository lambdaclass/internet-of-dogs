import React from 'react';
import { Linking } from 'react-native';
import { act, screen, userEvent } from '@testing-library/react-native';

import type { PushAdapter } from '../src/api/pushNotifications';
import type { Owner } from '../src/domain/types';
import { SettingsScreen } from '../src/screens/settings/SettingsScreen';
import { reply, type Reply } from '../test-utils/fetch';
import { renderWithServices } from '../test-utils/render';
import {
  createTestServices,
  FakePush,
  OWNER,
  TOKEN,
} from '../test-utils/services';

const ME = 'GET /api/v1/auth/me';
const PATCH_ME = 'PATCH /api/v1/auth/me';
const REGISTER = 'POST /api/v1/push/mobile-tokens';

const me = (community_handle: Owner['community_handle']) =>
  reply(200, { owner: { ...OWNER, community_handle }, demo_mode: false });

async function start({
  handle = null,
  pushAdapter,
  routes,
}: {
  handle?: string | null;
  pushAdapter?: PushAdapter;
  routes?: Record<string, Reply | Reply[]>;
} = {}) {
  const context = createTestServices({
    storedToken: TOKEN,
    pushAdapter,
    routes: { [ME]: me(handle), ...routes },
  });
  await context.services.authStore.getState().bootstrap();
  await renderWithServices(<SettingsScreen />, context.services);
  return { ...context, user: userEvent.setup() };
}

const button = (name: string) => screen.getByRole('button', { name });

describe('community handle', () => {
  const input = () => screen.getByLabelText('Community handle');

  it('sets a handle', async () => {
    const { user, fetch, services } = await start({
      routes: { [PATCH_ME]: me('ana_bsas') },
    });
    expect(input()).toHaveDisplayValue('');
    expect(button('Save Handle')).toBeDisabled();
    expect(
      screen.queryByRole('button', { name: 'Remove Handle' }),
    ).not.toBeOnTheScreen();

    await user.type(input(), ' ana_bsas ');
    await user.press(button('Save Handle'));

    expect(
      await screen.findByRole('button', { name: 'Remove Handle' }),
    ).toBeOnTheScreen();
    expect(fetch.requests(PATCH_ME)[0]?.json).toEqual({
      community_handle: 'ana_bsas',
    });
    expect(services.authStore.getState().owner?.community_handle).toBe(
      'ana_bsas',
    );
    expect(input()).toHaveDisplayValue('ana_bsas');
    expect(button('Save Handle')).toBeDisabled();
  });

  it.each([
    ['the button', 'Remove Handle'],
    ['saving it blank', 'Save Handle'],
  ])('clears it with %s, as null', async (_name, label) => {
    const { user, fetch } = await start({
      handle: 'ana',
      routes: { [PATCH_ME]: me(null) },
    });
    if (label === 'Save Handle') {
      await user.clear(input());
    }
    await user.press(button(label));
    expect(await screen.findByDisplayValue('')).toBeOnTheScreen();
    expect(fetch.requests(PATCH_ME)[0]?.json).toEqual({
      community_handle: null,
    });
    expect(
      screen.queryByRole('button', { name: 'Remove Handle' }),
    ).not.toBeOnTheScreen();
  });

  it('counts characters like the backend', async () => {
    const { user } = await start();
    // 40 code points, 80 UTF-16 units.
    await user.paste(input(), '🐶'.repeat(40));
    expect(button('Save Handle')).toBeEnabled();
    await user.paste(input(), '🐶'.repeat(41));
    expect(button('Save Handle')).toBeDisabled();
    expect(screen.getByRole('alert')).toHaveTextContent(/at most 40/);
  });

  it('keeps what was typed when saving fails', async () => {
    const { user } = await start({
      handle: 'ana',
      routes: { [PATCH_ME]: new TypeError('Network request failed') },
    });
    await user.clear(input());
    await user.type(input(), 'luna');
    await user.press(button('Save Handle'));
    expect(await screen.findByRole('alert')).toHaveTextContent(
      /Could not save the handle: Could not reach the server/,
    );
    expect(input()).toHaveDisplayValue('luna');
  });
});

describe('push notifications', () => {
  const status = () => screen.getByTestId('push-status');

  it('says when this build has none', async () => {
    const { services } = await start();
    await act(() => services.push.register());
    expect(status()).toHaveTextContent(/^Not available in this version/);
    expect(
      screen.queryByRole('button', { name: 'Try Again' }),
    ).not.toBeOnTheScreen();
  });

  it('refused: asks again, or opens the system settings', async () => {
    const openSettings = jest
      .spyOn(Linking, 'openSettings')
      .mockResolvedValue(undefined);
    const pushAdapter = new FakePush({ answer: 'denied' });
    const { user, services } = await start({
      pushAdapter,
      routes: { [REGISTER]: reply(201, { id: 'token-id' }) },
    });
    await act(() => services.push.register());
    expect(status()).toHaveTextContent(/^Off\. Allow notifications/);

    await user.press(button('Open System Settings'));
    expect(openSettings).toHaveBeenCalledTimes(1);
    openSettings.mockRestore();

    pushAdapter.answer = 'granted';
    await user.press(button('Try Again'));
    expect(await screen.findByText(/^On\. This phone/)).toBeOnTheScreen();
    expect(
      screen.queryByRole('button', { name: 'Try Again' }),
    ).not.toBeOnTheScreen();
  });

  it('failed: says why and tries again', async () => {
    const { user, services } = await start({
      pushAdapter: new FakePush(),
      routes: {
        [REGISTER]: [
          new TypeError('Network request failed'),
          reply(201, { id: 'token-id' }),
        ],
      },
    });
    await act(() => services.push.register());
    expect(status()).toHaveTextContent(
      /Could not turn them on: Could not reach the server/,
    );
    await user.press(button('Try Again'));
    expect(await screen.findByText(/^On\. This phone/)).toBeOnTheScreen();
  });
});
