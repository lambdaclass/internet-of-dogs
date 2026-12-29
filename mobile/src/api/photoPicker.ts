/**
 * Photos for a report of a lost or found dog, from the phone's library or its
 * camera, ready to be sent: small enough and of a type the backend accepts
 * (`Domain.Photo`). The app only sees the photos the person chooses.
 *
 * Behind `PhotoPickerAdapter`, so the screens do not depend on the native
 * library (`react-native-image-picker`) and tests pass a fake.
 */

import { NativeModules, Platform } from 'react-native';
import {
  launchCamera,
  launchImageLibrary,
  type Asset,
  type CameraOptions,
} from 'react-native-image-picker';

import { REPORT_PHOTO_MAX_BYTES } from '../domain/limits';
import type { CommunityReportPhotoPayload } from '../domain/types';

export type PhotoSource = 'library' | 'camera';

export interface PickedPhoto {
  /** A temporary file on the phone, to show the photo. */
  uri: string;
  /** What is sent of it. */
  payload: CommunityReportPhotoPayload;
}

/** Why a chosen photo was left out. */
export type PhotoProblem =
  | 'too_many'
  | 'too_large'
  /** Not a JPEG, PNG or WebP image. */
  | 'unsupported'
  /** The phone could not read it, for example from iCloud while offline. */
  | 'unreadable';

export type PhotoPickerResult =
  | {
      status: 'picked';
      photos: PickedPhoto[];
      /** The last problem, when some of the chosen photos were left out. */
      problem: PhotoProblem | null;
    }
  | { status: 'cancelled' }
  /** The phone's settings do not let the app use its camera or photos. */
  | { status: 'denied' }
  /** This phone (or simulator) has no camera. */
  | { status: 'no_camera' }
  | { status: 'failed' };

/** The phone's photos, as the report form needs them. */
export interface PhotoPickerAdapter {
  /** Lets the person choose up to `limit` photos, or take one. Never rejects. */
  pick(source: PhotoSource, limit: number): Promise<PhotoPickerResult>;
}

/**
 * The web app tries 1600, 1200 and 800 pixels until a photo fits in
 * `REPORT_PHOTO_MAX_BYTES`. The library resizes only once, and leaves a PNG a
 * PNG, such as a cropped screenshot: as iOS encodes them, most photos saved as
 * one take over 2 MiB at 1200 pixels and some at 1000, but they fit at 900.
 */
const PHOTO_MAX_SIDE = 900;

const OPTIONS: CameraOptions = {
  mediaType: 'photo',
  maxWidth: PHOTO_MAX_SIDE,
  maxHeight: PHOTO_MAX_SIDE,
  // Below 1, so that every photo is encoded again. That turns HEIC into JPEG,
  // and leaves the place where it was taken behind.
  quality: 0.8,
  includeBase64: true,
};

/**
 * The type of an image by its first bytes, like `Photo.sniff/1`, which refuses
 * a photo declared as another type. The library's own `type` cannot be sent:
 * it says `image/jpg` on iOS, and `image/heic` for a converted JPEG on Android.
 */
const SIGNATURES: readonly [
  RegExp,
  CommunityReportPhotoPayload['content_type'],
][] = [
  [/^\/9j\//, 'image/jpeg'],
  [/^iVBORw0KGgo/, 'image/png'],
  // `RIFF`, four bytes of size, `WEBP`.
  [/^UklGR.{6}XRUJQ/, 'image/webp'],
];

/** How many bytes a base64 text stands for. */
function base64Bytes(data: string): number {
  const padding = data.endsWith('==') ? 2 : data.endsWith('=') ? 1 : 0;
  return (data.length * 3) / 4 - padding;
}

function readAsset({ uri, base64 }: Asset): PickedPhoto | PhotoProblem {
  if (!uri || !base64) {
    return 'unreadable';
  }
  const type = SIGNATURES.find(([signature]) => signature.test(base64))?.[1];
  if (type === undefined) {
    return 'unsupported';
  }
  if (base64Bytes(base64) > REPORT_PHOTO_MAX_BYTES) {
    return 'too_large';
  }
  return { uri, payload: { content_type: type, data_base64: base64 } };
}

/** `PhotoOrientationModule.kt`, in the Android app only. */
interface PhotoOrientationModule {
  /**
   * A copy of the photo with its pixels turned as its EXIF orientation says,
   * and without EXIF; `null` when they are upright already.
   */
  normalize(uri: string): Promise<{ uri: string; base64: string } | null>;
}

/**
 * On Android the library resizes the pixels as the camera saved them and only
 * copies the EXIF orientation, which the backend drops (`Photo.strip/2`): the
 * photo would be shown sideways. iOS turns the pixels itself. A photo that
 * cannot be turned is sent as it is.
 */
async function uprightAsset(asset: Asset): Promise<Asset> {
  const native: PhotoOrientationModule | null | undefined =
    NativeModules.PhotoOrientation;
  if (Platform.OS !== 'android' || !native || !asset.uri) {
    return asset;
  }
  try {
    const upright = await native.normalize(asset.uri);
    return upright === null ? asset : { ...asset, ...upright };
  } catch (error) {
    console.warn('Could not turn a photo upright', error);
    return asset;
  }
}

/** The adapter over `react-native-image-picker`. */
export function createPhotoPickerAdapter(): PhotoPickerAdapter {
  return {
    pick: async (source, limit) => {
      try {
        const { didCancel, errorCode, errorMessage, assets } =
          source === 'camera'
            ? await launchCamera(OPTIONS)
            : await launchImageLibrary({ ...OPTIONS, selectionLimit: limit });
        if (didCancel) {
          return { status: 'cancelled' };
        }
        if (errorCode === 'permission') {
          return { status: 'denied' };
        }
        if (errorCode === 'camera_unavailable') {
          return { status: 'no_camera' };
        }
        if (errorCode !== undefined || assets === undefined) {
          console.warn('Could not get a photo', errorCode, errorMessage);
          return { status: 'failed' };
        }
        const photos: PickedPhoto[] = [];
        // Android's older pickers let the person choose more than `limit`.
        let problem: PhotoProblem | null =
          assets.length > limit ? 'too_many' : null;
        const chosen = await Promise.all(
          assets.slice(0, limit).map(uprightAsset),
        );
        for (const asset of chosen) {
          const photo = readAsset(asset);
          if (typeof photo === 'string') {
            problem = photo;
          } else {
            photos.push(photo);
          }
        }
        return { status: 'picked', photos, problem };
      } catch (error) {
        console.warn('Could not get a photo', error);
        return { status: 'failed' };
      }
    },
  };
}
