import React, { useState } from 'react';
import { Text, View } from 'react-native';

import { useIsOnline } from '../../hooks/useConnectivity';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { shared, usePalette } from '../../ui/theme';

export interface ErrorStateProps {
  /** What failed: `Could not load your pets`. */
  title: string;
  /** Why (`describeError`). While offline that is the reason instead. */
  reason: string;
  onRetry: () => void;
  /** The retry is in progress. */
  retrying?: boolean;
  /** Of the message; the button's is `<testID>-retry`. */
  testID?: string;
}

/**
 * Something that could not be loaded, and a way to try again. While offline
 * a paused query has no error to show, so render this for missing data too
 * (`!online && data === undefined`); it then loads once back online.
 */
export function ErrorState({
  title,
  reason,
  onRetry,
  retrying = false,
  testID = 'error-state',
}: ErrorStateProps) {
  const { connectivity } = useServices();
  const colors = usePalette();
  const online = useIsOnline();
  const [checking, setChecking] = useState(false);

  const retry = async () => {
    if (!online) {
      setChecking(true);
      const reachable = await connectivity.check();
      setChecking(false);
      if (!reachable) {
        return;
      }
    }
    onRetry();
  };

  return (
    <View style={[shared.card, { backgroundColor: colors.card }]}>
      <Text
        accessibilityRole="alert"
        style={{ color: colors.error }}
        testID={testID}
      >
        {title}:{' '}
        {online
          ? reason
          : 'You are offline. It will load once you are back online.'}
      </Text>
      <Button
        label="Retry"
        variant="secondary"
        busy={retrying || checking}
        onPress={retry}
        testID={`${testID}-retry`}
      />
    </View>
  );
}
