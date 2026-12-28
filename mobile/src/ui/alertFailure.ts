import { Alert } from 'react-native';

import { ApiError, describeError } from '../api/client';

/**
 * Like `describeError`, for what is posted to the public Lost & Found, which
 * takes only so many reports, comments and flags an hour, and photos only up
 * to a size (a proxy may allow less than the backend).
 */
export function describePostError(error: unknown): string {
  if (error instanceof ApiError) {
    if (error.status === 429) {
      const minutes = Math.max(
        1,
        Math.ceil((error.retryAfterSeconds ?? 60) / 60),
      );
      return `Too many posts from here. Try again in ${minutes} min.`;
    }
    if (error.status === 413) {
      return 'The photos are too large. Remove one and try again.';
    }
  }
  return describeError(error);
}

/**
 * Say that a quick action failed, in a dialog: a card has no room for it, and
 * may be gone by then. Not when the session expired, which the sign-in screen
 * says already.
 */
export function alertFailure(
  title: string,
  error: unknown,
  describe: (error: unknown) => string = describeError,
): void {
  if (error instanceof ApiError && error.isUnauthorized) {
    return;
  }
  Alert.alert(title, describe(error));
}
