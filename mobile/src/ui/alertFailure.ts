import { Alert } from 'react-native';

import { ApiError, describeError } from '../api/client';

/**
 * Say that a quick action failed, in a dialog: a card has no room for it, and
 * may be gone by then. Not when the session expired, which the sign-in screen
 * says already.
 */
export function alertFailure(title: string, error: unknown): void {
  if (error instanceof ApiError && error.isUnauthorized) {
    return;
  }
  Alert.alert(title, describeError(error));
}
