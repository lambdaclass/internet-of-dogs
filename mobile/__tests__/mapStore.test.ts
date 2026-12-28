import { createMapStore } from '../src/state/mapStore';
import { LUNA, REX } from '../test-utils/fixtures';

const NOW = Date.parse('2026-12-22T12:00:00Z');

function setup() {
  let now = NOW;
  const store = createMapStore(() => now);
  return {
    get: store.getState,
    store,
    advance: (ms: number) => {
      now += ms;
    },
  };
}

it('starts live, following, with nothing chosen', () => {
  expect(setup().get()).toMatchObject({
    selectedDeviceId: null,
    followMode: true,
    userLocationGranted: false,
    mapMode: 'live',
    historyRange: '1h',
    playbackIndex: 0,
    isPlaying: false,
    playbackSpeed: 1,
  });
});

it('choosing a pet follows it again after a manual pan', () => {
  const { get } = setup();
  get().selectDevice(LUNA);
  get().setFollowMode(false);
  expect(get().followMode).toBe(false);

  get().selectDevice(REX);
  expect(get()).toMatchObject({ selectedDeviceId: REX, followMode: true });
});

it('remembers that the person may be shown, until signing out', () => {
  const { get } = setup();
  get().setUserLocationGranted(true);
  get().selectDevice(LUNA);
  expect(get().userLocationGranted).toBe(true);
  get().reset();
  expect(get().userLocationGranted).toBe(false);
});

it('enters history from the start, with a range that ends then', () => {
  const { get, advance } = setup();
  get().setPlaybackIndex(7);
  advance(1000);
  get().enterHistory(LUNA);
  expect(get()).toMatchObject({
    selectedDeviceId: LUNA,
    mapMode: 'history',
    historyTo: NOW + 1000,
    playbackIndex: 0,
    isPlaying: false,
  });
});

it('a new range rewinds and ends now; the speed stays', () => {
  const { get, advance } = setup();
  get().enterHistory(LUNA);
  get().setPlaybackSpeed(5);
  get().setPlaying(true);
  get().setPlaybackIndex(40);
  advance(60_000);

  get().setHistoryRange('7d');
  expect(get()).toMatchObject({
    historyRange: '7d',
    historyTo: NOW + 60_000,
    playbackIndex: 0,
    isPlaying: false,
    playbackSpeed: 5,
  });
});

it('leaving history follows the pet live again', () => {
  const { get } = setup();
  get().enterHistory(LUNA);
  get().setFollowMode(false);
  get().setPlaying(true);
  get().exitHistory();
  expect(get()).toMatchObject({
    selectedDeviceId: LUNA,
    mapMode: 'live',
    followMode: true,
    isPlaying: false,
  });
});

it('another pet rewinds the playback, the same one does not', () => {
  const { get } = setup();
  get().enterHistory(LUNA);
  get().setPlaybackIndex(5);
  get().selectDevice(LUNA);
  expect(get().playbackIndex).toBe(5);
  get().selectDevice(REX);
  expect(get().playbackIndex).toBe(0);
});

it('keeps the playback index a whole number from 0', () => {
  const { get } = setup();
  get().setPlaybackIndex(-3);
  expect(get().playbackIndex).toBe(0);
  get().setPlaybackIndex(4.9);
  expect(get().playbackIndex).toBe(4);
});

it('reset forgets the previous account', () => {
  const { get } = setup();
  get().enterHistory(LUNA);
  get().setPlaybackSpeed(2);
  get().reset();
  expect(get()).toMatchObject({
    selectedDeviceId: null,
    mapMode: 'live',
    playbackSpeed: 1,
  });
});
