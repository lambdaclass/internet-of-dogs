/**
 * @format
 */

import React from 'react';
import { render, screen, userEvent } from '@testing-library/react-native';

import App from '../App';
import { config } from '../src/config';

const originalFetch = globalThis.fetch;

function mockFetch(implementation: () => Promise<unknown>) {
  const fetchMock = jest.fn(implementation);
  globalThis.fetch = fetchMock as unknown as typeof fetch;
  return fetchMock;
}

function jsonResponse(status: number, body: unknown) {
  return Promise.resolve({
    status,
    text: () => Promise.resolve(JSON.stringify(body)),
  });
}

afterEach(() => {
  globalThis.fetch = originalFetch;
});

it('shows the app title and the configured URLs', async () => {
  await render(<App />);

  expect(
    screen.getByRole('header', { name: 'Internet of Dogs' }),
  ).toBeOnTheScreen();
  expect(screen.getByTestId('config-api-base-url')).toHaveTextContent(
    config.apiBaseUrl,
  );
  expect(screen.getByTestId('config-ws-base-url')).toHaveTextContent(
    config.wsBaseUrl,
  );
  expect(screen.getByText('Not checked yet.')).toBeOnTheScreen();
});

it('checks /health and shows a healthy backend', async () => {
  const fetchMock = mockFetch(() =>
    jsonResponse(200, { status: 'ok', database: 'connected' }),
  );
  const user = userEvent.setup();
  await render(<App />);

  await user.press(screen.getByRole('button', { name: 'Check /health' }));

  expect(
    await screen.findByText('Backend OK · database connected'),
  ).toBeOnTheScreen();
  expect(fetchMock).toHaveBeenCalledWith(
    `${config.apiBaseUrl}/health`,
    expect.objectContaining({ method: 'GET' }),
  );
});

it('shows a degraded backend (503)', async () => {
  mockFetch(() =>
    jsonResponse(503, { status: 'degraded', database: 'disconnected' }),
  );
  const user = userEvent.setup();
  await render(<App />);

  await user.press(screen.getByRole('button', { name: 'Check /health' }));

  expect(
    await screen.findByText('Backend degraded · database disconnected'),
  ).toBeOnTheScreen();
});

it('shows a network failure', async () => {
  mockFetch(() => Promise.reject(new TypeError('Network request failed')));
  const user = userEvent.setup();
  await render(<App />);

  await user.press(screen.getByRole('button', { name: 'Check /health' }));

  expect(await screen.findByTestId('health-status')).toHaveTextContent(
    /^Backend unreachable · Network request failed \(GET \/health\)/,
  );
});
