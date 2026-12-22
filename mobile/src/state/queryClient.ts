/**
 * The app's TanStack Query client. Server data stays fresh through the live
 * WebSocket (`../api/wsCacheSync.ts`), so queries are not refetched on every
 * mount; requests that failed for lack of a connection are retried, HTTP
 * errors (a `401` signs out, a `404` is an answer) are not. Offline
 * (`../api/connectivity.ts`) queries pause, but mutations fail at once: a
 * lost report or a deletion must not be sent later, when nobody expects it.
 */

import { QueryClient } from '@tanstack/react-query';

import { ApiError } from '../api/client';

export const MAX_RETRIES = 2;

export function shouldRetry(failureCount: number, error: unknown): boolean {
  if (failureCount >= MAX_RETRIES) {
    return false;
  }
  if (error instanceof ApiError) {
    return error.isConnectivity || error.status >= 500;
  }
  return true;
}

export function createQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        retry: shouldRetry,
        staleTime: 30_000,
        gcTime: 10 * 60_000,
      },
      mutations: {
        retry: false,
        networkMode: 'always',
      },
    },
  });
}
