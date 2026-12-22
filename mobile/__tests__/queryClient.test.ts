import { ApiError } from '../src/api/client';
import { createQueryClient, shouldRetry } from '../src/state/queryClient';

const error = (kind: ApiError['kind'], status: number) =>
  new ApiError({ kind, status, method: 'GET', path: '/x', message: 'x' });

it('retries connectivity failures and server errors, twice at most', () => {
  expect(shouldRetry(0, error('network', 0))).toBe(true);
  expect(shouldRetry(1, error('timeout', 0))).toBe(true);
  expect(shouldRetry(0, error('http', 503))).toBe(true);
  expect(shouldRetry(2, error('network', 0))).toBe(false);
  expect(shouldRetry(0, new Error('other'))).toBe(true);
});

it('never retries client errors', () => {
  for (const status of [400, 401, 403, 404, 409]) {
    expect(shouldRetry(0, error('http', status))).toBe(false);
  }
  expect(shouldRetry(0, error('invalid_response', 200))).toBe(false);
  expect(shouldRetry(0, error('aborted', 0))).toBe(false);
});

it('the app client uses the policy', () => {
  const client = createQueryClient();
  expect(client.getDefaultOptions().queries?.retry).toBe(shouldRetry);
  expect(client.getDefaultOptions().mutations?.retry).toBe(false);
  // Offline they fail at once instead of being sent later.
  expect(client.getDefaultOptions().mutations?.networkMode).toBe('always');
});
