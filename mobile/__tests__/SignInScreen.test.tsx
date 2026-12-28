/**
 * @format
 */

import React from 'react';
import { screen, userEvent, waitFor } from '@testing-library/react-native';

import { MOBILE_OAUTH_REDIRECT_URL } from '../src/api/oauth';
import type { AuthProviders, DemoAccountsResponse } from '../src/domain/types';
import { SignInScreen } from '../src/screens/auth/SignInScreen';
import { reply } from '../test-utils/fetch';
import { renderWithServices } from '../test-utils/render';
import {
  BASE_URL,
  createTestServices,
  fakeBrowser,
  MOBILE_CODE,
  OWNER,
  session,
  TOKEN,
  type TestServiceOptions,
} from '../test-utils/services';

const PROVIDERS = 'GET /api/v1/auth/providers';
const DEMO_ACCOUNTS = 'GET /api/v1/auth/demo-accounts';

function providers(overrides: Partial<AuthProviders> = {}) {
  return reply(200, {
    providers: ['google', 'apple'],
    demo_mode: false,
    dev_auth_enabled: false,
    ...overrides,
  } satisfies AuthProviders);
}

const DEMO: DemoAccountsResponse = {
  demo_mode: true,
  accounts: [
    {
      email: 'sofia@demo.local',
      display_name: 'Sofía',
      pet_count: 2,
      role: 'owner',
    },
    {
      email: 'admin@demo.local',
      display_name: 'Demo Admin',
      pet_count: 1,
      role: 'admin',
    },
  ],
};

async function setup(options: TestServiceOptions = {}) {
  const context = createTestServices(options);
  await renderWithServices(<SignInScreen />, context.services);
  return { ...context, user: userEvent.setup() };
}

it('shows the configured providers, and nothing for demo or dev', async () => {
  await setup({ routes: { [PROVIDERS]: providers() } });

  expect(screen.getByText('Loading sign-in options…')).toBeOnTheScreen();
  expect(
    await screen.findByRole('button', { name: 'Continue with Google' }),
  ).toBeOnTheScreen();
  expect(
    screen.getByRole('button', { name: 'Continue with Apple' }),
  ).toBeOnTheScreen();
  expect(screen.queryByText('Demo Accounts')).not.toBeOnTheScreen();
  expect(screen.queryByText('Dev Sign-in')).not.toBeOnTheScreen();
  expect(screen.getByText(BASE_URL)).toBeOnTheScreen();
});

it('only lists the providers the server has', async () => {
  await setup({ routes: { [PROVIDERS]: providers({ providers: ['apple'] }) } });

  expect(
    await screen.findByRole('button', { name: 'Continue with Apple' }),
  ).toBeOnTheScreen();
  expect(
    screen.queryByRole('button', { name: 'Continue with Google' }),
  ).not.toBeOnTheScreen();
});

it('says so when the server has no sign-in method', async () => {
  await setup({ routes: { [PROVIDERS]: providers({ providers: [] }) } });
  expect(
    await screen.findByText('This server has no sign-in method configured.'),
  ).toBeOnTheScreen();
});

it('signs in with Google through the system browser', async () => {
  const browser = fakeBrowser({
    type: 'success',
    url: `${MOBILE_OAUTH_REDIRECT_URL}?code=${MOBILE_CODE}`,
  });
  const { user, services, fetch, storage } = await setup({
    browser,
    routes: {
      [PROVIDERS]: providers(),
      'POST /api/v1/auth/oauth/mobile-exchange': reply(200, session()),
    },
  });

  await user.press(
    await screen.findByRole('button', { name: 'Continue with Google' }),
  );

  await waitFor(() =>
    expect(services.authStore.getState().status).toBe('authenticated'),
  );
  expect(browser.openAuth).toHaveBeenCalledWith(
    expect.stringContaining(
      `${BASE_URL}/api/v1/auth/oauth/google/start?return_to=mobile&code_challenge=`,
    ),
    MOBILE_OAUTH_REDIRECT_URL,
  );
  expect(
    fetch.requests('POST /api/v1/auth/oauth/mobile-exchange')[0]?.json,
  ).toEqual({ code: MOBILE_CODE, code_verifier: expect.any(String) });
  expect(services.authStore.getState().owner).toEqual(OWNER);
  expect(storage.token).toBe(TOKEN);
});

it('shows why a sign-in failed', async () => {
  const { user } = await setup({
    browser: fakeBrowser({
      type: 'success',
      url: `${MOBILE_OAUTH_REDIRECT_URL}?auth_error=unverified_email`,
    }),
    routes: { [PROVIDERS]: providers() },
  });

  await user.press(
    await screen.findByRole('button', { name: 'Continue with Apple' }),
  );

  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Your Apple account has no verified email address, so it cannot be used to sign in.',
  );
});

it('disables every sign-in while one is in progress', async () => {
  let finish: (value: { type: string }) => void = () => {};
  const browser = fakeBrowser();
  browser.openAuth.mockImplementationOnce(
    () =>
      new Promise(resolve => {
        finish = resolve;
      }),
  );
  const { user } = await setup({
    browser,
    routes: { [PROVIDERS]: providers({ dev_auth_enabled: true }) },
  });

  const google = await screen.findByRole('button', {
    name: 'Continue with Google',
  });
  await user.press(google);

  expect(google).toBeBusy();
  expect(google).toBeDisabled();
  expect(
    screen.getByRole('button', { name: 'Continue with Apple' }),
  ).toBeDisabled();

  finish({ type: 'cancel' });
  await waitFor(() => expect(google).toBeEnabled());
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
});

it('lists the demo accounts in demo mode and signs in with one', async () => {
  const { user, services, fetch } = await setup({
    routes: {
      [PROVIDERS]: providers({ providers: [], demo_mode: true }),
      [DEMO_ACCOUNTS]: reply(200, DEMO),
      'POST /api/v1/auth/demo-login': reply(200, session()),
    },
  });

  expect(await screen.findByText('Demo Accounts')).toBeOnTheScreen();
  expect(
    await screen.findByText('sofia@demo.local · 2 pets'),
  ).toBeOnTheScreen();
  expect(screen.getByText('admin@demo.local · 1 pet')).toBeOnTheScreen();
  expect(screen.getByText('Demo Admin · admin')).toBeOnTheScreen();

  await user.press(screen.getByRole('button', { name: 'Sign in as Sofía' }));

  await waitFor(() =>
    expect(services.authStore.getState().status).toBe('authenticated'),
  );
  expect(fetch.requests('POST /api/v1/auth/demo-login')[0]?.json).toEqual({
    email: 'sofia@demo.local',
  });
});

it('does not ask for demo accounts outside demo mode', async () => {
  const { fetch } = await setup({ routes: { [PROVIDERS]: providers() } });
  await screen.findByRole('button', { name: 'Continue with Google' });
  expect(fetch.requests(DEMO_ACCOUNTS)).toHaveLength(0);
});

it('offers the development sign-in when the server enables it', async () => {
  const { user, services, fetch } = await setup({
    routes: {
      [PROVIDERS]: providers({ providers: [], dev_auth_enabled: true }),
      'POST /api/v1/auth/dev-session': reply(200, session()),
    },
  });

  expect(await screen.findByText('Dev Sign-in')).toBeOnTheScreen();
  const button = screen.getByRole('button', { name: 'Sign in (dev)' });
  expect(button).toBeDisabled();

  await user.type(screen.getByLabelText('Email'), 'dev@example.com');
  await user.type(
    screen.getByLabelText('Display name (optional)'),
    'Dev Person',
  );
  expect(button).toBeEnabled();
  await user.press(button);

  await waitFor(() =>
    expect(services.authStore.getState().status).toBe('authenticated'),
  );
  expect(fetch.requests('POST /api/v1/auth/dev-session')[0]?.json).toEqual({
    email: 'dev@example.com',
    display_name: 'Dev Person',
  });
});

it('shows the server error of a failed development sign-in', async () => {
  const { user } = await setup({
    routes: {
      [PROVIDERS]: providers({ providers: [], dev_auth_enabled: true }),
      'POST /api/v1/auth/dev-session': reply(400, {
        error: 'email must be a valid email address',
      }),
    },
  });

  await user.type(await screen.findByLabelText('Email'), 'nope');
  await user.press(screen.getByRole('button', { name: 'Sign in (dev)' }));

  expect(await screen.findByRole('alert')).toHaveTextContent(
    'email must be a valid email address',
  );
});

it('lets the person retry when the server is unreachable', async () => {
  const { user, fetch } = await setup({
    routes: { [PROVIDERS]: new TypeError('Network request failed') },
  });

  expect(await screen.findByTestId('providers-error')).toHaveTextContent(
    `Could not load the sign-in options: Could not reach the server at ${BASE_URL}.`,
  );

  fetch.route(PROVIDERS, providers());
  await user.press(screen.getByRole('button', { name: 'Retry' }));

  expect(
    await screen.findByRole('button', { name: 'Continue with Google' }),
  ).toBeOnTheScreen();
});
