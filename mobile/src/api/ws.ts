/**
 * Live updates: a WebSocket to `GET /api/v1/ws` (every event about the
 * owner's devices, plus community map events about other owners' pets) and,
 * while the community map is open, another to `GET /api/v1/community/ws`
 * (Lost & Found reports; public, so it ignores the token). Each is
 * authenticated with `Authorization: Bearer pts_...` (React Native's
 * WebSocket takes headers; native handshakes send no `Origin`, which the
 * backend's same-origin check allows).
 *
 * - Reconnects after any drop with exponential backoff: 1 s, 2 s, 4 s, ...
 *   capped at 30 s (each delay shortened by up to 20 % of jitter, never
 *   below 1 s), and resets the backoff once a connection opens.
 * - Follows `AppState`: closes the socket in the background (iOS suspends
 *   it anyway) and reconnects at once when the app is active again.
 * - `reconnect()` skips the backoff once the network is back
 *   (`./connectivity.ts`).
 * - Sends the backend's `ping` text frame every 25 s (the public endpoint
 *   closes connections that are silent for 120 s); a connection that
 *   then stays silent for two intervals is considered dead and replaced.
 * - Parses every frame into a typed `WsEvent`; malformed frames and unknown
 *   event types are dropped (newer servers may add types).
 * - A handshake refused with `401` notifies the `onUnauthorized` listeners
 *   (the app checks the session, and signs out, which disconnects, when it
 *   is gone) and is only retried after the longest delay (30 s).
 */

import { AppState } from 'react-native';

import { config } from '../config';
import type { LiveEvent, LiveEventType } from '../domain/types';
import { LIVE_SOCKET_PING } from '../domain/types';

/** Every frame the server sends (`../domain/types.ts`, `LiveEvent`). */
export type WsEvent = LiveEvent;

export type ConnectionStatus =
  | 'disconnected'
  | 'connecting'
  | 'connected'
  | 'reconnecting';

/** The part of React Native's `WebSocket` the client uses. */
export interface WebSocketLike {
  onopen: (() => void) | null;
  onmessage: ((event: { data?: unknown }) => void) | null;
  onerror: ((event: { message?: string }) => void) | null;
  onclose: ((event: { code?: number; reason?: string }) => void) | null;
  send(data: string): void;
  close(code?: number, reason?: string): void;
}

export type WebSocketFactory = (url: string, token: string) => WebSocketLike;

/** The part of React Native's `AppState` the client uses. */
export interface AppStateLike {
  readonly currentState: string | null | undefined;
  addEventListener(
    type: 'change',
    listener: (state: string) => void,
  ): { remove(): void };
}

export interface LiveSocketOptions {
  /** Defaults to `${config.wsBaseUrl}/api/v1/ws`. */
  url?: string;
  /** Defaults to React Native's `WebSocket` with the Bearer header. */
  createSocket?: WebSocketFactory;
  /** Defaults to React Native's `AppState`; `null` ignores app state. */
  appState?: AppStateLike | null;
  initialBackoffMs?: number;
  maxBackoffMs?: number;
  /** `0` disables the heartbeat. */
  heartbeatIntervalMs?: number;
  /** Jitter source in [0, 1); defaults to `Math.random`. */
  random?: () => number;
}

export const DEFAULT_INITIAL_BACKOFF_MS = 1_000;
export const DEFAULT_MAX_BACKOFF_MS = 30_000;
export const DEFAULT_HEARTBEAT_INTERVAL_MS = 25_000;

const MAX_JITTER = 0.2;
const NORMAL_CLOSURE = 1000;

const EVENT_TYPES: ReadonlySet<LiveEventType> = new Set<LiveEventType>([
  'connected',
  'pong',
  'device_created',
  'device_updated',
  'device_deleted',
  'config_updated',
  'safe_zone_created',
  'safe_zone_updated',
  'safe_zone_deleted',
  'telemetry',
  'alert_acknowledged',
  'community_pet_updated',
  'community_pet_removed',
  'community_report_created',
  'community_report_updated',
  'community_report_resolved',
  'community_report_update_added',
]);

const feedUrl = (wsBaseUrl: string, path: string) =>
  `${wsBaseUrl.replace(/\/+$/, '')}${path}`;

/** The account feed: `${wsBaseUrl}/api/v1/ws`. */
export function accountFeedUrl(wsBaseUrl: string = config.wsBaseUrl): string {
  return feedUrl(wsBaseUrl, '/api/v1/ws');
}

/** The public Lost & Found feed: `${wsBaseUrl}/api/v1/community/ws`. */
export function reportsFeedUrl(wsBaseUrl: string = config.wsBaseUrl): string {
  return feedUrl(wsBaseUrl, '/api/v1/community/ws');
}

/** A frame as a typed event, or `null` when it is not JSON or of an unknown type. */
export function parseWsEvent(data: unknown): WsEvent | null {
  if (typeof data !== 'string') {
    return null;
  }
  let value: unknown;
  try {
    value = JSON.parse(data);
  } catch {
    return null;
  }
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    return null;
  }
  const { type } = value as { type?: unknown };
  return typeof type === 'string' && EVENT_TYPES.has(type as LiveEventType)
    ? (value as WsEvent)
    : null;
}

/**
 * The delay before reconnect attempt `attempt` (0 = first retry):
 * `initial * 2^attempt` capped at `max`, minus up to 20 % jitter, at least
 * `initial`.
 */
export function backoffDelay(
  attempt: number,
  random: () => number = Math.random,
  initialMs: number = DEFAULT_INITIAL_BACKOFF_MS,
  maxMs: number = DEFAULT_MAX_BACKOFF_MS,
): number {
  const exponential = Math.min(maxMs, initialMs * 2 ** Math.min(attempt, 30));
  const jittered = Math.round(exponential * (1 - MAX_JITTER * random()));
  return Math.max(initialMs, jittered);
}

/** Whether a handshake failure says the server answered `401`. */
export function isUnauthorizedHandshake(message: string | undefined): boolean {
  // OkHttp: "Expected HTTP 101 response but was '401 Unauthorized'";
  // SocketRocket: "Received bad response code from server: 401."
  return message !== undefined && /\b401\b/.test(message);
}

const defaultCreateSocket: WebSocketFactory = (url, token) =>
  new WebSocket(url, null, {
    headers: { Authorization: `Bearer ${token}` },
  }) as unknown as WebSocketLike;

type Listener<T> = (value: T) => void;

function notifyAll<T>(listeners: Set<Listener<T>>, value: T, what: string) {
  for (const listener of [...listeners]) {
    try {
      listener(value);
    } catch (error) {
      console.error(`LiveSocketClient ${what} listener failed`, error);
    }
  }
}

export class LiveSocketClient {
  private readonly url: string;
  private readonly createSocket: WebSocketFactory;
  private readonly appState: AppStateLike | null;
  private readonly initialBackoffMs: number;
  private readonly maxBackoffMs: number;
  private readonly heartbeatIntervalMs: number;
  private readonly random: () => number;

  private readonly eventListeners = new Set<Listener<WsEvent>>();
  private readonly statusListeners = new Set<Listener<ConnectionStatus>>();
  private readonly unauthorizedListeners = new Set<Listener<void>>();

  private status: ConnectionStatus = 'disconnected';
  private token: string | null = null;
  private socket: WebSocketLike | null = null;
  /** Bumped for every socket, so events of replaced sockets are ignored. */
  private generation = 0;
  private attempt = 0;
  private hasConnected = false;
  private inBackground = false;
  private lastFrameAt = 0;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private heartbeatTimer: ReturnType<typeof setInterval> | null = null;
  private appStateSubscription: { remove(): void } | null = null;

  constructor(options: LiveSocketOptions = {}) {
    this.url = options.url ?? accountFeedUrl();
    this.createSocket = options.createSocket ?? defaultCreateSocket;
    this.appState =
      options.appState === undefined ? AppState : options.appState;
    this.initialBackoffMs =
      options.initialBackoffMs ?? DEFAULT_INITIAL_BACKOFF_MS;
    this.maxBackoffMs = options.maxBackoffMs ?? DEFAULT_MAX_BACKOFF_MS;
    this.heartbeatIntervalMs =
      options.heartbeatIntervalMs ?? DEFAULT_HEARTBEAT_INTERVAL_MS;
    this.random = options.random ?? Math.random;
  }

  // Public API ---------------------------------------------------------------

  getStatus = (): ConnectionStatus => this.status;

  /** Receive every typed event; returns the unsubscribe function. */
  subscribe(listener: Listener<WsEvent>): () => void {
    this.eventListeners.add(listener);
    return () => {
      this.eventListeners.delete(listener);
    };
  }

  /** Follow the connection status (`useSyncExternalStore`-compatible). */
  onStatusChange = (listener: Listener<ConnectionStatus>): (() => void) => {
    this.statusListeners.add(listener);
    return () => {
      this.statusListeners.delete(listener);
    };
  };

  /** Called when the server refuses the handshake with `401`. */
  onUnauthorized(listener: () => void): () => void {
    this.unauthorizedListeners.add(listener);
    return () => {
      this.unauthorizedListeners.delete(listener);
    };
  }

  /**
   * Connect with this session token (again, after a refused handshake or a
   * token change; a no-op while already connected or connecting with it).
   */
  connect(token: string): void {
    const sameToken = token === this.token;
    if (
      sameToken &&
      this.socket !== null &&
      (this.status === 'connected' || this.status === 'connecting')
    ) {
      return;
    }
    this.token = token;
    this.attempt = 0;
    this.hasConnected = sameToken && this.hasConnected;
    this.watchAppState();
    this.clearReconnectTimer();
    this.dropSocket();
    if (this.inBackground) {
      this.setStatus('disconnected');
      return;
    }
    this.open();
  }

  /**
   * Replace the connection now, whatever its state and the backoff; does
   * nothing while signed out or in the background.
   */
  reconnect(): void {
    if (this.token === null || this.inBackground) {
      return;
    }
    this.attempt = 0;
    this.clearReconnectTimer();
    this.dropSocket();
    this.open();
  }

  /** Close the connection and stop reconnecting (sign-out). */
  disconnect(): void {
    this.token = null;
    this.attempt = 0;
    this.hasConnected = false;
    this.clearReconnectTimer();
    this.dropSocket();
    this.appStateSubscription?.remove();
    this.appStateSubscription = null;
    this.inBackground = false;
    this.setStatus('disconnected');
  }

  // Connection ---------------------------------------------------------------

  private open(): void {
    const token = this.token;
    if (token === null) {
      return;
    }
    this.dropSocket();
    this.setStatus(
      this.hasConnected || this.attempt > 0 ? 'reconnecting' : 'connecting',
    );
    const generation = ++this.generation;
    let socket: WebSocketLike;
    try {
      socket = this.createSocket(this.url, token);
    } catch (error) {
      console.warn('Could not open the live updates socket', error);
      this.scheduleReconnect();
      return;
    }
    this.socket = socket;
    const current = () => generation === this.generation;

    socket.onopen = () => {
      if (!current()) {
        return;
      }
      this.attempt = 0;
      this.hasConnected = true;
      this.lastFrameAt = Date.now();
      this.startHeartbeat();
      this.setStatus('connected');
    };
    socket.onmessage = event => {
      if (!current()) {
        return;
      }
      this.lastFrameAt = Date.now();
      const parsed = parseWsEvent(event.data);
      if (parsed !== null) {
        notifyAll(this.eventListeners, parsed, 'event');
      }
    };
    socket.onerror = event => {
      if (!current()) {
        return;
      }
      if (isUnauthorizedHandshake(event.message)) {
        this.refused();
      }
      // Anything else is followed by `onclose`, which reconnects.
    };
    socket.onclose = event => {
      if (!current()) {
        return;
      }
      if (isUnauthorizedHandshake(event.reason)) {
        this.refused();
        return;
      }
      this.socket = null;
      this.stopHeartbeat();
      this.scheduleReconnect();
    };
  }

  /**
   * The handshake was refused with `401`: let the app check the session (a
   * listener may disconnect), then retry only after the longest delay.
   */
  private refused(): void {
    this.clearReconnectTimer();
    this.dropSocket();
    notifyAll(this.unauthorizedListeners, undefined, 'unauthorized');
    // Unless a listener has already reconnected or disconnected.
    if (this.socket === null && this.reconnectTimer === null) {
      this.scheduleReconnect(this.maxBackoffMs);
    }
  }

  private scheduleReconnect(delayMs?: number): void {
    if (this.token === null || this.inBackground) {
      this.setStatus('disconnected');
      return;
    }
    this.clearReconnectTimer();
    const delay =
      delayMs ??
      backoffDelay(
        this.attempt,
        this.random,
        this.initialBackoffMs,
        this.maxBackoffMs,
      );
    this.attempt += 1;
    this.setStatus('reconnecting');
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      this.open();
    }, delay);
  }

  /** Close the current socket without triggering a reconnect. */
  private dropSocket(): void {
    this.stopHeartbeat();
    const socket = this.socket;
    this.socket = null;
    this.generation += 1;
    if (socket !== null) {
      socket.onopen = null;
      socket.onmessage = null;
      socket.onerror = null;
      socket.onclose = null;
      try {
        socket.close(NORMAL_CLOSURE);
      } catch {
        // Already closed.
      }
    }
  }

  private clearReconnectTimer(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  // Heartbeat ----------------------------------------------------------------

  private startHeartbeat(): void {
    this.stopHeartbeat();
    if (this.heartbeatIntervalMs <= 0) {
      return;
    }
    this.heartbeatTimer = setInterval(() => {
      const socket = this.socket;
      if (socket === null) {
        return;
      }
      if (Date.now() - this.lastFrameAt > 2 * this.heartbeatIntervalMs) {
        // No pong (or anything else) for two intervals: a dead connection
        // (a network change often leaves one behind without a close).
        this.dropSocket();
        this.scheduleReconnect();
        return;
      }
      try {
        socket.send(LIVE_SOCKET_PING);
      } catch {
        // `onclose` follows.
      }
    }, this.heartbeatIntervalMs);
  }

  private stopHeartbeat(): void {
    if (this.heartbeatTimer !== null) {
      clearInterval(this.heartbeatTimer);
      this.heartbeatTimer = null;
    }
  }

  // App state ----------------------------------------------------------------

  private watchAppState(): void {
    if (this.appState === null || this.appStateSubscription !== null) {
      return;
    }
    this.inBackground = this.appState.currentState === 'background';
    this.appStateSubscription = this.appState.addEventListener(
      'change',
      state => this.handleAppState(state),
    );
  }

  private handleAppState(state: string): void {
    if (this.token === null) {
      return;
    }
    if (state === 'background') {
      this.inBackground = true;
      this.clearReconnectTimer();
      this.dropSocket();
      this.setStatus('disconnected');
    } else if (state === 'active') {
      const wasInBackground = this.inBackground;
      this.inBackground = false;
      if (
        wasInBackground ||
        this.status === 'reconnecting' ||
        this.status === 'disconnected'
      ) {
        // Back in the foreground: reconnect now, not after the backoff.
        this.reconnect();
      }
    }
  }

  private setStatus(status: ConnectionStatus): void {
    if (status !== this.status) {
      this.status = status;
      notifyAll(this.statusListeners, status, 'status');
    }
  }
}
