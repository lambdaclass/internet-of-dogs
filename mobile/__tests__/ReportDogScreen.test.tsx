/**
 * The photos of a new report. The rest of the form is tested with the map that
 * opens it (`CommunityMapScreen.test.tsx`).
 */

import {
  act,
  fireEvent,
  screen,
  userEvent,
  waitFor,
} from '@testing-library/react-native';

import type { FetchResponse } from '../src/api/client';
import type {
  PhotoPickerResult,
  PhotoProblem,
  PickedPhoto,
} from '../src/api/photoPicker';
import { ReportDogScreen } from '../src/screens/community/ReportDogScreen';
import { reply, type Reply } from '../test-utils/fetch';
import { communityReport, reportDetail } from '../test-utils/fixtures';
import { renderStackScreen } from '../test-utils/navigation';
import { createTestServices } from '../test-utils/services';

const SEND = 'POST /api/v1/community/reports';
const CREATED = reply(201, {
  report: reportDetail(communityReport('new'), { can_manage: true }),
});

const photo = (name: string): PickedPhoto => ({
  uri: `file:///tmp/${name}.jpg`,
  payload: { content_type: 'image/jpeg', data_base64: `/9j/${name}` },
});
const picked = (
  names: string[],
  problem: PhotoProblem | null = null,
): PhotoPickerResult => ({
  status: 'picked',
  photos: names.map(photo),
  problem,
});

afterEach(() => jest.restoreAllMocks());

async function start(answer: Reply | Reply[] = CREATED) {
  const context = createTestServices({ routes: { [SEND]: answer } });
  await renderStackScreen(
    'ReportDog',
    ReportDogScreen,
    {
      region: {
        latitude: -34.6,
        longitude: -58.4,
        latitudeDelta: 0.1,
        longitudeDelta: 0.1,
      },
    },
    context.services,
  );
  const user = userEvent.setup();
  return {
    ...context,
    user,
    /** Press a button for photos, which answers `result`. */
    async pick(result: PhotoPickerResult, button = 'choose-photos') {
      context.photoPicker.result = result;
      await user.press(screen.getByTestId(button));
    },
    async send() {
      for (const field of ['pet-name', 'colors', 'description']) {
        await fireEvent.changeText(
          screen.getByTestId(`report-${field}`),
          'Black',
        );
      }
      await user.press(screen.getByTestId('send-report'));
    },
  };
}

const shown = () =>
  screen
    .queryAllByTestId(/^report-photo-/)
    .map(image => image.props.source.uri.replace(/^.*\/|\.jpg$/g, ''));

it('shows the chosen photos, and sends them in that order', async () => {
  const { pick, send, photoPicker, fetch } = await start();
  await pick(picked(['a', 'b']));
  expect(photoPicker.pick).toHaveBeenLastCalledWith('library', 3);
  expect(shown()).toEqual(['a', 'b']);
  await pick(picked(['c']), 'take-photo');
  expect(photoPicker.pick).toHaveBeenLastCalledWith('camera', 1);
  expect(shown()).toEqual(['a', 'b', 'c']);

  await send();
  expect(await screen.findByText('Main screen')).toBeOnTheScreen();
  expect(fetch.requests(SEND)).toHaveLength(1);
  expect(fetch.requests(SEND)[0]?.json).toMatchObject({
    photos: [
      { content_type: 'image/jpeg', data_base64: '/9j/a' },
      { content_type: 'image/jpeg', data_base64: '/9j/b' },
      { content_type: 'image/jpeg', data_base64: '/9j/c' },
    ],
  });
});

it('takes no more than three, until one is removed', async () => {
  const { pick, user, send, photoPicker, fetch } = await start();
  await pick(picked(['a', 'b', 'c']));
  expect(screen.getByTestId('choose-photos')).toBeDisabled();
  expect(screen.getByTestId('take-photo')).toBeDisabled();

  await user.press(screen.getByRole('button', { name: 'Remove photo 2' }));
  expect(shown()).toEqual(['a', 'c']);
  await pick(picked(['d']));
  expect(photoPicker.pick).toHaveBeenLastCalledWith('library', 1);
  expect(shown()).toEqual(['a', 'c', 'd']);

  await send();
  await waitFor(() =>
    expect(fetch.requests(SEND)[0]?.json).toMatchObject({
      photos: [
        { data_base64: '/9j/a' },
        { data_base64: '/9j/c' },
        { data_base64: '/9j/d' },
      ],
    }),
  );
});

it('changes nothing when the person chooses none', async () => {
  const { pick } = await start();
  await pick(picked(['a']));
  await pick({ status: 'cancelled' });
  expect(shown()).toEqual(['a']);
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
});

it.each<[PhotoPickerResult, RegExp, string[]]>([
  [picked(['a'], 'too_large'), /too large/, ['a']],
  [picked([], 'unsupported'), /JPEG, PNG or WebP/, []],
  [picked([], 'unreadable'), /could not be read/, []],
  [picked(['a', 'b', 'c'], 'too_many'), /at most 3 photos/, ['a', 'b', 'c']],
  [{ status: 'denied' }, /system settings/, []],
  [{ status: 'no_camera' }, /camera is not available/, []],
  [{ status: 'failed' }, /Could not get the photo/, []],
])('says why a photo is missing: %j', async (result, message, photos) => {
  const { pick } = await start();
  await pick(result);
  expect(screen.getByRole('alert')).toHaveTextContent(message);
  expect(shown()).toEqual(photos);
});

it('forgets the problem at the next try', async () => {
  const { pick } = await start();
  await pick({ status: 'failed' });
  await pick(picked(['a']));
  expect(screen.queryByRole('alert')).not.toBeOnTheScreen();
});

it('opens one picker at a time', async () => {
  const { user, photoPicker } = await start();
  let answer: (result: PhotoPickerResult) => void = () => {};
  photoPicker.pick.mockImplementationOnce(
    () =>
      new Promise(resolve => {
        answer = resolve;
      }),
  );
  await user.press(screen.getByTestId('take-photo'));
  expect(screen.getByTestId('take-photo')).toBeBusy();
  expect(screen.getByTestId('choose-photos')).toBeDisabled();
  await user.press(screen.getByTestId('choose-photos'));
  expect(photoPicker.pick).toHaveBeenCalledTimes(1);

  await act(async () => answer(picked(['a'])));
  expect(shown()).toEqual(['a']);
  expect(screen.getByTestId('choose-photos')).toBeEnabled();
});

it('cannot be changed on its way', async () => {
  let respond: (response: FetchResponse) => void = () => {};
  const { pick, send } = await start(
    () =>
      new Promise<FetchResponse>(resolve => {
        respond = resolve;
      }),
  );
  await pick(picked(['a']));
  await send();
  expect(screen.getByTestId('remove-photo-0')).toBeDisabled();
  expect(screen.getByTestId('choose-photos')).toBeDisabled();
  expect(screen.getByTestId('take-photo')).toBeDisabled();

  // Left without an answer, its timeout would outlive the tests.
  await act(async () => respond(CREATED));
  expect(await screen.findByText('Main screen')).toBeOnTheScreen();
});

it.each<[string, Reply, string]>([
  [
    'too many reports',
    reply(
      429,
      { error: 'Too many requests, try again later' },
      { 'retry-after': '1801' },
    ),
    'Could not send the report: Too many posts from here. Try again in 31 min.',
  ],
  [
    'more than a proxy lets through',
    reply(413, '<html>'),
    'Could not send the report: The photos are too large. Remove one and try again.',
  ],
  [
    'a photo the server refuses',
    reply(400, { error: 'photos.0: photo is not a valid JPEG image' }),
    'Could not send the report: photos.0: photo is not a valid JPEG image',
  ],
])('keeps the photos after %s', async (_name, failure, message) => {
  const { pick, send } = await start(failure);
  await pick(picked(['a']));
  await send();
  expect(await screen.findByRole('alert')).toHaveTextContent(message);
  expect(shown()).toEqual(['a']);
});
