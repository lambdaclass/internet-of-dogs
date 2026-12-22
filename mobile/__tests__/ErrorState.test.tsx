import React from 'react';
import { act, screen, userEvent } from '@testing-library/react-native';
import { onlineManager } from '@tanstack/react-query';

import type { FetchResponse } from '../src/api/client';
import {
  ErrorState,
  type ErrorStateProps,
} from '../src/components/common/ErrorState';
import { reply } from '../test-utils/fetch';
import { renderWithServices } from '../test-utils/render';
import { createTestServices } from '../test-utils/services';

const HEALTH = 'GET /health';

async function start(props: Partial<ErrorStateProps> = {}) {
  const context = createTestServices({
    routes: { [HEALTH]: reply(200, { status: 'ok' }) },
  });
  const onRetry = jest.fn();
  await renderWithServices(
    <ErrorState
      title="Could not load your pets"
      reason="Internal server error"
      onRetry={onRetry}
      {...props}
    />,
    context.services,
  );
  return { ...context, onRetry, user: userEvent.setup() };
}

const retryButton = () => screen.getByRole('button', { name: 'Retry' });

afterEach(() => act(() => onlineManager.setOnline(true)));

it('says what failed and why, and retries', async () => {
  const { user, onRetry, fetch } = await start();
  expect(screen.getByRole('alert')).toHaveTextContent(
    'Could not load your pets: Internal server error',
  );
  await user.press(retryButton());
  expect(onRetry).toHaveBeenCalledTimes(1);
  expect(fetch.requests(HEALTH)).toHaveLength(0);
});

it('cannot be pressed again while retrying', async () => {
  const { user, onRetry } = await start({ retrying: true });
  expect(retryButton()).toBeBusy();
  await user.press(retryButton());
  expect(onRetry).not.toHaveBeenCalled();
});

it('has test IDs for the message and the button', async () => {
  await start({ testID: 'pets-error' });
  expect(screen.getByTestId('pets-error')).toBe(screen.getByRole('alert'));
  expect(screen.getByTestId('pets-error-retry')).toBe(retryButton());
});

it('offline, that is the reason, and retrying looks for the server first', async () => {
  const { user, onRetry, fetch } = await start();
  await act(() => onlineManager.setOnline(false));
  expect(screen.getByRole('alert')).toHaveTextContent(
    'Could not load your pets: You are offline. It will load once you are back online.',
  );

  fetch.setOffline(true);
  await user.press(retryButton());
  expect(fetch.requests(HEALTH)).toHaveLength(1);
  expect(onRetry).not.toHaveBeenCalled();
  expect(retryButton()).toBeEnabled();

  let respond: (response: FetchResponse) => void = () => {};
  fetch.setOffline(false);
  fetch.route(
    HEALTH,
    () =>
      new Promise<FetchResponse>(resolve => {
        respond = resolve;
      }),
  );
  await user.press(retryButton());
  expect(retryButton()).toBeBusy();
  await act(async () => respond(reply(200, { status: 'ok' })));
  expect(onRetry).toHaveBeenCalledTimes(1);
  expect(retryButton()).toBeEnabled();
});
