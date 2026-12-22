import React from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { useIsOnline } from '../../hooks/useConnectivity';
import { useDevices } from '../../hooks/useDevices';
import { usePalette } from '../../ui/theme';

/**
 * Above the signed-in app while the server cannot be reached: what is on
 * screen comes from the cache and is not live.
 */
export function OfflineBanner() {
  return useIsOnline() ? null : <Banner />;
}

function Banner() {
  const colors = usePalette();
  const insets = useSafeAreaInsets();
  const hasData = useDevices().data !== undefined;
  return (
    <View
      style={[
        styles.banner,
        {
          paddingTop: insets.top + 8,
          backgroundColor: colors.card,
          borderBottomColor: colors.warn,
        },
      ]}
    >
      <Text
        accessibilityLiveRegion="polite"
        style={[styles.text, { color: colors.warn }]}
        testID="offline-banner"
      >
        {hasData
          ? 'You are offline. Showing the last data loaded.'
          : 'You are offline. Your pets will load once you are back online.'}
      </Text>
    </View>
  );
}

const styles = StyleSheet.create({
  banner: {
    paddingHorizontal: 16,
    paddingBottom: 8,
    borderBottomWidth: 2,
  },
  text: {
    fontSize: 14,
    fontWeight: '600',
    textAlign: 'center',
  },
});
