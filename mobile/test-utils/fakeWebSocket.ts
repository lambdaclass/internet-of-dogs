/**
 * Scripted stand-ins for React Native's `WebSocket` and `AppState`, for
 * `LiveSocketClient` (`createSocket` and `appState` options).
 */

import type {
  AppStateLike,
  WebSocketFactory,
  WebSocketLike,
} from '../src/api/ws';

export class FakeSocket implements WebSocketLike {
  onopen: WebSocketLike['onopen'] = null;
  onmessage: WebSocketLike['onmessage'] = null;
  onerror: WebSocketLike['onerror'] = null;
  onclose: WebSocketLike['onclose'] = null;
  readonly sent: string[] = [];
  closedWith: number | undefined | null = null;

  constructor(readonly url: string, readonly token: string) {}

  get closedByClient(): boolean {
    return this.closedWith !== null;
  }

  send(data: string): void {
    this.sent.push(data);
  }

  close(code?: number): void {
    this.closedWith = code;
  }

  // Server side ---------------------------------------------------------------

  /** The handshake succeeded, and the server sent `{"type":"connected"}`. */
  accept(): void {
    this.onopen?.();
    this.receive({ type: 'connected' });
  }

  receive(frame: unknown): void {
    this.onmessage?.({
      data: typeof frame === 'string' ? frame : JSON.stringify(frame),
    });
  }

  /** The connection dropped (or the handshake failed) with this message. */
  fail(message = 'Connection reset', code = 1006): void {
    this.onerror?.({ message });
    this.onclose?.({ code, reason: message });
  }

  /** The handshake was refused with `401`, as OkHttp reports it. */
  refuse401(): void {
    this.fail("Expected HTTP 101 response but was '401 Unauthorized'");
  }
}

export function fakeSockets() {
  const sockets: FakeSocket[] = [];
  const createSocket: WebSocketFactory = jest.fn(
    (url: string, token: string) => {
      const socket = new FakeSocket(url, token);
      sockets.push(socket);
      return socket;
    },
  );
  return {
    createSocket,
    sockets,
    /** The most recently opened socket (throws when none was opened). */
    last(): FakeSocket {
      const socket = sockets[sockets.length - 1];
      if (socket === undefined) {
        throw new Error('No socket was opened');
      }
      return socket;
    },
  };
}

export class FakeAppState implements AppStateLike {
  currentState: string = 'active';
  private readonly listeners = new Set<(state: string) => void>();

  addEventListener(_type: 'change', listener: (state: string) => void) {
    this.listeners.add(listener);
    return { remove: () => this.listeners.delete(listener) };
  }

  get listenerCount(): number {
    return this.listeners.size;
  }

  change(state: string): void {
    this.currentState = state;
    for (const listener of [...this.listeners]) {
      listener(state);
    }
  }
}
