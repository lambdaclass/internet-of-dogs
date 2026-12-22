/**
 * Whether the backend can be reached, for TanStack Query's `onlineManager`:
 * while offline its queries pause, and once back online they go on, and the
 * stale ones are fetched again.
 *
 * What counts is an answer from `GET /health`, not the phone's own idea of
 * "internet": a server on the local network works without internet, and a
 * working network does not help when the server is down. So the phone's
 * network (NetInfo), a request that got no answer and a dropped live socket
 * only say *when* to look. A live socket that connects needs no further
 * proof. Nothing is polled while online; while offline the server is asked
 * again every `RETRY_MS`.
 */

import NetInfo from '@react-native-community/netinfo';
import { onlineManager } from '@tanstack/react-query';

import { ApiError, type ApiClient } from './client';
import type { Api } from './endpoints';
import type { AppStateLike, LiveSocketClient } from './ws';

/** The phone's network, as far as `createConnectivity` needs it. */
export interface ConnectivityAdapter {
  /** Calls `listener` soon after subscribing and on every network change. */
  onNetworkChange(listener: () => void): () => void;
}

export interface Connectivity {
  /** Keep `onlineManager` up to date until the returned function is called. */
  start(): () => void;
  /** Look now; resolves with whether the server answered. */
  check(): Promise<boolean>;
}

export interface ConnectivityDependencies {
  adapter: ConnectivityAdapter;
  client: Pick<ApiClient, 'onNetworkFailure'>;
  api: Pick<Api, 'health'>;
  liveSocket: Pick<LiveSocketClient, 'onStatusChange' | 'reconnect'>;
  appState: AppStateLike;
}

export const RETRY_MS = 10_000;
export const HEALTH_TIMEOUT_MS = 5_000;

export const netInfoAdapter: ConnectivityAdapter = {
  onNetworkChange: listener => {
    // NetInfo would otherwise ask a Google server whether there is internet.
    NetInfo.configure({ reachabilityShouldRun: () => false });
    let network: string | undefined;
    return NetInfo.addEventListener(({ type, isConnected }) => {
      // It also reports signal strength and the like.
      const next = `${type} ${isConnected}`;
      if (next !== network) {
        network = next;
        listener();
      }
    });
  },
};

export function createConnectivity({
  adapter,
  client,
  api,
  liveSocket,
  appState,
}: ConnectivityDependencies): Connectivity {
  let started = false;
  let running: Promise<boolean> | null = null;
  /** Something changed during the request, so its outcome says nothing. */
  let outdated = false;
  let retryTimer: ReturnType<typeof setTimeout> | null = null;

  async function serverAnswers(): Promise<boolean> {
    try {
      await api.health({ timeoutMs: HEALTH_TIMEOUT_MS });
      return true;
    } catch (error) {
      // Any HTTP status is an answer. A page that is not JSON is not: that is
      // the sign-in page of a Wi-Fi network.
      return error instanceof ApiError && error.kind === 'http';
    }
  }

  function clearRetry(): void {
    if (retryTimer !== null) {
      clearTimeout(retryTimer);
      retryTimer = null;
    }
  }

  function setOnline(online: boolean): void {
    clearRetry();
    if (!started) {
      return;
    }
    if (!online && appState.currentState !== 'background') {
      retryTimer = setTimeout(check, RETRY_MS);
    }
    onlineManager.setOnline(online);
  }

  async function look(): Promise<boolean> {
    let online: boolean;
    do {
      outdated = false;
      online = await serverAnswers();
    } while (outdated);
    if (started && online && !onlineManager.isOnline()) {
      // Now, not after its backoff; a connection of the previous network may
      // also look open for a while.
      liveSocket.reconnect();
    }
    setOnline(online);
    return online;
  }

  function check(): Promise<boolean> {
    running ??= look().finally(() => {
      running = null;
    });
    return running;
  }

  /** Look, and not by a request that started before now. */
  function lookAnew(): void {
    outdated = true;
    check();
  }

  return {
    check,
    start: () => {
      started = true;
      const subscriptions = [
        adapter.onNetworkChange(lookAnew),
        client.onNetworkFailure(check),
        liveSocket.onStatusChange(status => {
          if (status === 'connected') {
            outdated = true;
            setOnline(true);
          } else if (status === 'reconnecting') {
            check();
          }
        }),
      ];
      const appStateSubscription = appState.addEventListener(
        'change',
        state => {
          if (state === 'active') {
            // A suspended app is not told about network changes, and its
            // requests time out.
            lookAnew();
          } else if (state === 'background') {
            clearRetry();
          }
        },
      );
      return () => {
        started = false;
        subscriptions.forEach(unsubscribe => unsubscribe());
        appStateSubscription.remove();
        clearRetry();
        onlineManager.setOnline(true);
      };
    },
  };
}
