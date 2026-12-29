/** The adapter over `react-native-image-picker`. */

import { NativeModules, Platform } from 'react-native';
import type { Asset, ImagePickerResponse } from 'react-native-image-picker';

import { createPhotoPickerAdapter } from '../src/api/photoPicker';
import { REPORT_PHOTO_MAX_BYTES } from '../src/domain/limits';

const native: Record<'launchCamera' | 'launchImageLibrary', jest.Mock> =
  jest.requireMock('react-native-image-picker');

// In every JavaScript engine the tests run on, but not in React Native's types.
declare const btoa: (binary: string) => string;

/** `size` bytes that start like a file of that type, in base64. */
const base64 = (start: number[], size = 64) => {
  const bytes = new Uint8Array(size);
  bytes.set(start);
  let binary = '';
  for (let at = 0; at < size; at += 8192) {
    binary += String.fromCharCode(...bytes.subarray(at, at + 8192));
  }
  return btoa(binary);
};
const ascii = (text: string) => [...text].map(char => char.charCodeAt(0));
const JPEG = [0xff, 0xd8, 0xff];
const PNG = [0x89, ...ascii('PNG'), 0x0d, 0x0a, 0x1a, 0x0a];
const webp = (...size: number[]) => [
  ...ascii('RIFF'),
  ...size,
  ...ascii('WEBP'),
];

const asset = (overrides: Partial<Asset> = {}): Asset => ({
  uri: 'file:///tmp/a.jpg',
  type: 'image/jpg',
  base64: base64(JPEG),
  ...overrides,
});
const answer = (response: ImagePickerResponse) =>
  native.launchImageLibrary.mockResolvedValueOnce(response);
const pick = (limit = 3) => createPhotoPickerAdapter().pick('library', limit);

beforeEach(() => jest.clearAllMocks());
afterEach(() => jest.restoreAllMocks());

it('chooses from the library, up to the limit, resized and in base64', async () => {
  answer({ assets: [asset()] });
  await expect(pick(2)).resolves.toEqual({
    status: 'picked',
    photos: [
      {
        uri: 'file:///tmp/a.jpg',
        payload: { content_type: 'image/jpeg', data_base64: base64(JPEG) },
      },
    ],
    problem: null,
  });
  expect(native.launchImageLibrary).toHaveBeenCalledWith({
    mediaType: 'photo',
    selectionLimit: 2,
    maxWidth: 900,
    maxHeight: 900,
    quality: 0.8,
    includeBase64: true,
  });
  expect(native.launchCamera).not.toHaveBeenCalled();
});

it('takes one with the camera, the same way', async () => {
  native.launchCamera.mockResolvedValueOnce({ assets: [asset()] });
  await expect(
    createPhotoPickerAdapter().pick('camera', 3),
  ).resolves.toMatchObject({ status: 'picked', photos: [{}] });
  expect(native.launchCamera).toHaveBeenCalledWith(
    expect.objectContaining({ maxWidth: 900, includeBase64: true }),
  );
  expect(native.launchImageLibrary).not.toHaveBeenCalled();
});

describe('the type that is sent', () => {
  it.each([
    ['image/jpeg', JPEG, 'image/jpg'],
    ['image/jpeg', JPEG, 'image/heic'],
    ['image/png', PNG, 'image/png'],
    ['image/webp', webp(0, 0, 0, 0), 'image/webp'],
    ['image/webp', webp(0xff, 0xff, 0xff, 0xff), undefined],
  ])(
    'is %s for the bytes %p, whatever the library says (%s)',
    async (type, bytes, said) => {
      answer({ assets: [asset({ base64: base64(bytes), type: said })] });
      await expect(pick()).resolves.toMatchObject({
        photos: [{ payload: { content_type: type } }],
      });
    },
  );

  it.each([
    ['a GIF', ascii('GIF89a')],
    ['HEIC', [0, 0, 0, 0x18, ...ascii('ftypheic')]],
    ['a WAV sound', [...ascii('RIFF'), 1, 2, 3, 4, ...ascii('WAVE')]],
  ])('cannot be that of %s', async (_name, bytes) => {
    answer({
      assets: [asset({ base64: base64(bytes), type: 'image/jpeg' })],
    });
    await expect(pick()).resolves.toEqual({
      status: 'picked',
      photos: [],
      problem: 'unsupported',
    });
  });
});

describe('the EXIF orientation of a photo', () => {
  const normalize = jest.fn();
  const TURNED = base64([...JPEG, 0xe0]);
  const sent = async () => {
    const result = await pick();
    return result.status === 'picked'
      ? result.photos.map(({ uri, payload }) => [uri, payload.data_base64])
      : result;
  };

  beforeEach(() => {
    normalize.mockReset();
    NativeModules.PhotoOrientation = { normalize };
    jest.replaceProperty(Platform, 'OS', 'android');
  });
  afterEach(() => {
    delete NativeModules.PhotoOrientation;
  });

  it('turns the pixels on Android, since the server drops it', async () => {
    normalize.mockImplementation(async (uri: string) =>
      uri === 'file:///sideways'
        ? { uri: 'file:///upright', base64: TURNED }
        : null,
    );
    answer({
      assets: [
        asset({ uri: 'file:///normal' }),
        asset({ uri: 'file:///sideways' }),
      ],
    });
    await expect(sent()).resolves.toEqual([
      ['file:///normal', base64(JPEG)],
      ['file:///upright', TURNED],
    ]);
    expect(normalize.mock.calls).toEqual([
      ['file:///normal'],
      ['file:///sideways'],
    ]);
  });

  it('is checked again: turned, a photo may be too large', async () => {
    normalize.mockResolvedValue({
      uri: 'file:///upright',
      base64: base64(JPEG, REPORT_PHOTO_MAX_BYTES + 1),
    });
    answer({ assets: [asset()] });
    await expect(pick()).resolves.toEqual({
      status: 'picked',
      photos: [],
      problem: 'too_large',
    });
  });

  it('sends the photo as it is when it cannot be turned', async () => {
    const warn = jest.spyOn(console, 'warn').mockImplementation(() => {});
    normalize.mockRejectedValue(new Error('Could not decode the photo'));
    answer({ assets: [asset()] });
    await expect(sent()).resolves.toEqual([
      ['file:///tmp/a.jpg', base64(JPEG)],
    ]);
    expect(warn).toHaveBeenCalledTimes(1);
  });

  it('is left alone in a build without the native module', async () => {
    delete NativeModules.PhotoOrientation;
    answer({ assets: [asset()] });
    await expect(sent()).resolves.toEqual([
      ['file:///tmp/a.jpg', base64(JPEG)],
    ]);
  });

  it('is left alone on iOS, which turns the pixels itself', async () => {
    jest.replaceProperty(Platform, 'OS', 'ios');
    answer({ assets: [asset()] });
    await expect(sent()).resolves.toEqual([
      ['file:///tmp/a.jpg', base64(JPEG)],
    ]);
    expect(normalize).not.toHaveBeenCalled();
  });

  it('is not looked for in photos over the limit, nor without a file', async () => {
    normalize.mockResolvedValue(null);
    answer({ assets: [asset({ uri: undefined }), asset()] });
    await expect(pick(1)).resolves.toMatchObject({ problem: 'unreadable' });
    expect(normalize).not.toHaveBeenCalled();
  });
});

it.each([
  [REPORT_PHOTO_MAX_BYTES - 1, null],
  [REPORT_PHOTO_MAX_BYTES, null],
  [REPORT_PHOTO_MAX_BYTES + 1, 'too_large'],
  [REPORT_PHOTO_MAX_BYTES + 2, 'too_large'],
])('a photo of %i bytes: %s', async (size, problem) => {
  answer({ assets: [asset({ base64: base64(JPEG, size) })] });
  await expect(pick()).resolves.toMatchObject({
    photos: { length: problem === null ? 1 : 0 },
    problem,
  });
});

it('keeps the good ones when another could not be read', async () => {
  answer({
    assets: [
      asset({ uri: 'file:///1' }),
      asset({ uri: 'file:///2', base64: undefined }),
      asset({ uri: 'file:///3' }),
    ],
  });
  await expect(pick()).resolves.toMatchObject({
    photos: [{ uri: 'file:///1' }, { uri: 'file:///3' }],
    problem: 'unreadable',
  });
});

it('leaves out those over the limit, which some phones let one choose', async () => {
  answer({
    assets: [asset({ uri: 'file:///1' }), asset({ uri: 'file:///2' })],
  });
  await expect(pick(1)).resolves.toMatchObject({
    photos: [{ uri: 'file:///1' }],
    problem: 'too_many',
  });
});

describe('without a photo', () => {
  it('says that the person closed it', async () => {
    await expect(pick()).resolves.toEqual({ status: 'cancelled' });
  });

  it.each([
    ['permission', 'denied'],
    ['camera_unavailable', 'no_camera'],
  ] as const)('says why: %s', async (errorCode, status) => {
    answer({ errorCode });
    await expect(pick()).resolves.toEqual({ status });
  });

  it('fails on any other error, or an empty answer', async () => {
    const warn = jest.spyOn(console, 'warn').mockImplementation(() => {});
    answer({ errorCode: 'others', errorMessage: 'Activity error' });
    await expect(pick()).resolves.toEqual({ status: 'failed' });
    answer({});
    await expect(pick()).resolves.toEqual({ status: 'failed' });
    expect(warn).toHaveBeenCalledTimes(2);
  });

  it('fails in a build without the native library', async () => {
    const warn = jest.spyOn(console, 'warn').mockImplementation(() => {});
    native.launchImageLibrary.mockRejectedValueOnce(new TypeError('null'));
    await expect(pick()).resolves.toEqual({ status: 'failed' });
    expect(warn).toHaveBeenCalledTimes(1);
  });
});
