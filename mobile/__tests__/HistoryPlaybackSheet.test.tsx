import React from 'react';
import {
  act,
  fireEvent,
  screen,
  userEvent,
} from '@testing-library/react-native';

import type { FetchResponse } from '../src/api/client';
import { HistoryPlaybackSheet } from '../src/screens/map/HistoryPlaybackSheet';
import { reply, type Reply } from '../test-utils/fetch';
import { LUNA, walk } from '../test-utils/fixtures';
import { renderWithServices } from '../test-utils/render';
import { createTestServices } from '../test-utils/services';

const HISTORY = `GET /api/v1/devices/${LUNA}/history`;
const HOUR = 3_600_000;

const route = (count: number) =>
  reply(200, { device_id: LUNA, count, points: walk(LUNA, count) });

async function start(
  history: Reply | Reply[],
  options?: Parameters<typeof userEvent.setup>[0],
) {
  const context = createTestServices({ routes: { [HISTORY]: history } });
  const { mapStore } = context.services;
  mapStore.getState().enterHistory(LUNA);
  await renderWithServices(
    <HistoryPlaybackSheet deviceId={LUNA} name="Luna" />,
    context.services,
  );
  return {
    ...context,
    user: userEvent.setup(options),
    playback: mapStore.getState,
    /** The query string of the latest history request. */
    lastQuery: () =>
      new URL(context.fetch.requests(HISTORY).at(-1)?.url ?? '').searchParams,
  };
}

const position = () => screen.getByTestId('playback-position');
const press = (name: string) => screen.getByRole('button', { name });

it('asks for the range, up to 1000 fixes, and shows its statistics', async () => {
  const { lastQuery, playback } = await start(route(5));

  expect(await screen.findByText('445 m')).toBeOnTheScreen();
  expect(screen.getByText('7.2 km/h')).toBeOnTheScreen();
  expect(screen.getByText('4 min')).toBeOnTheScreen();
  expect(position()).toHaveTextContent(/0\.0 km\/h · 82 % · 1 \/ 5$/);
  expect(screen.queryByTestId('history-truncated')).not.toBeOnTheScreen();

  const query = lastQuery();
  const to = playback().historyTo;
  expect(query.get('to')).toBe(new Date(to).toISOString());
  expect(query.get('from')).toBe(new Date(to - HOUR).toISOString());
  expect(query.get('limit')).toBe('1000');
});

it('loads another range from its start', async () => {
  const { user, lastQuery, playback } = await start([route(5), route(9)]);
  await screen.findByText(/1 \/ 5/);
  await user.press(press('Next'));

  await user.press(screen.getByRole('radio', { name: 'Time range: 7 days' }));
  expect(await screen.findByText(/1 \/ 9/)).toBeOnTheScreen();
  const query = lastQuery();
  expect(
    Date.parse(query.get('to') ?? '') - Date.parse(query.get('from') ?? ''),
  ).toBe(7 * 24 * HOUR);
  expect(playback().historyRange).toBe('7d');
  expect(
    screen.getByRole('radio', { name: 'Time range: 7 days' }),
  ).toBeChecked();
});

it('steps through the fixes, within the route', async () => {
  const { user, playback } = await start(route(3));
  await screen.findByText(/1 \/ 3/);
  expect(press('Previous')).toBeDisabled();

  await user.press(press('Next'));
  await user.press(press('Next'));
  expect(position()).toHaveTextContent(/3 \/ 3$/);
  expect(press('Next')).toBeDisabled();
  await user.press(press('Previous'));
  expect(playback().playbackIndex).toBe(1);
});

it('moves along the timeline by touch and by accessibility actions', async () => {
  const { playback } = await start(route(101));
  await screen.findByText(/1 \/ 101/);
  const scrubber = screen.getByTestId('scrubber');
  await fireEvent(scrubber, 'layout', {
    nativeEvent: { layout: { width: 200 } },
  });
  const touch = (type: string, locationX: number) =>
    fireEvent(scrubber, type, { nativeEvent: { locationX } });

  await touch('responderGrant', 50);
  expect(playback().playbackIndex).toBe(25);
  await touch('responderMove', 500);
  expect(playback().playbackIndex).toBe(100);
  await touch('responderMove', -20);
  expect(playback().playbackIndex).toBe(0);

  const action = (actionName: string) =>
    fireEvent(scrubber, 'accessibilityAction', { nativeEvent: { actionName } });
  await action('increment');
  expect(playback().playbackIndex).toBe(5);
  await action('decrement');
  await action('decrement');
  expect(playback().playbackIndex).toBe(0);
});

describe('playing', () => {
  // Only the clock: promises and React stay real.
  beforeEach(() => {
    jest.useFakeTimers({
      now: Date.parse('2026-12-22T12:00:00Z'),
      doNotFake: ['nextTick', 'queueMicrotask', 'setImmediate'],
    });
  });
  afterEach(() => jest.useRealTimers());

  const startFaked = (history: Reply) =>
    start(history, { advanceTimers: jest.advanceTimersByTime });
  const elapse = (ms: number) => act(() => jest.advanceTimersByTime(ms));

  it('plays to the end at one fix per second, stops, and starts over', async () => {
    const { user, playback } = await startFaked(route(4));
    await screen.findByText(/1 \/ 4/);

    await user.press(press('Play'));
    expect(press('Pause')).toBeOnTheScreen();
    await elapse(1100);
    expect(playback().playbackIndex).toBe(1);
    await elapse(5000);
    expect(playback()).toMatchObject({ playbackIndex: 3, isPlaying: false });

    await user.press(press('Play'));
    expect(playback()).toMatchObject({ playbackIndex: 0, isPlaying: true });
    await user.press(press('Pause'));
    await elapse(3000);
    expect(playback()).toMatchObject({ playbackIndex: 0, isPlaying: false });
  });

  it('plays faster at 5x, and a long route in about a minute', async () => {
    const { user, playback } = await startFaked(route(601));
    await screen.findByText(/1 \/ 601/);

    await user.press(press('Play'));
    const played = playback().playbackIndex;
    await elapse(6000);
    expect(playback().playbackIndex - played).toBeGreaterThanOrEqual(58);
    expect(playback().playbackIndex - played).toBeLessThanOrEqual(61);

    await user.press(screen.getByRole('radio', { name: 'Playback speed: 5x' }));
    const faster = playback().playbackIndex;
    await elapse(2000);
    expect(playback().playbackIndex - faster).toBeGreaterThanOrEqual(97);
    expect(playback().playbackIndex - faster).toBeLessThanOrEqual(101);
  });

  it('stepping pauses', async () => {
    const { user, playback } = await startFaked(route(50));
    await screen.findByText(/1 \/ 50/);
    await user.press(press('Play'));
    await user.press(press('Next'));
    expect(playback().isPlaying).toBe(false);
  });
});

it('warns when the range has more fixes than were loaded', async () => {
  await start(route(1000));
  expect(await screen.findByTestId('history-truncated')).toHaveTextContent(
    /only the first 1000 fixes/,
  );
});

it('has nothing to play with a single fix, or none', async () => {
  const { user } = await start([route(1), route(0)]);
  await screen.findByText(/1 \/ 1/);
  expect(press('Play')).toBeDisabled();

  await user.press(screen.getByRole('radio', { name: 'Time range: 24 h' }));
  expect(
    await screen.findByText('No fixes in this time range. Try a longer one.'),
  ).toBeOnTheScreen();
  expect(screen.queryByRole('button', { name: 'Play' })).toBeNull();
});

it('shows progress while loading', async () => {
  let respond: (response: FetchResponse) => void = () => {};
  await start(
    () =>
      new Promise<FetchResponse>(resolve => {
        respond = resolve;
      }),
  );
  expect(screen.getByLabelText('Loading the route')).toBeOnTheScreen();
  await act(async () => respond(route(2)));
  expect(await screen.findByText(/1 \/ 2/)).toBeOnTheScreen();
  expect(screen.queryByLabelText('Loading the route')).toBeNull();
});

it('says when the route could not be loaded, and retries', async () => {
  const { user, fetch } = await start(
    reply(404, { error: 'Device not found' }),
  );
  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Could not load the route: Device not found',
  );
  fetch.route(HISTORY, route(2));
  await user.press(press('Retry'));
  expect(await screen.findByText(/1 \/ 2/)).toBeOnTheScreen();
});

it('closes back to the live map', async () => {
  const { user, playback } = await start(route(2));
  await screen.findByText(/1 \/ 2/);
  await user.press(press('Close'));
  expect(playback().mapMode).toBe('live');
});
