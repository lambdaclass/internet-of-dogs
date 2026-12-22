import React from 'react';
import { StyleSheet, Text, View } from 'react-native';

import { Button } from '../../ui/Button';
import { shared, usePalette } from '../../ui/theme';

/**
 * A new collar token (`ptk_...`), which the server never shows again. The
 * text is selectable, so a long press copies it. The caller keeps the token
 * only in component state and forgets it on `onDone`.
 */
export function TokenReveal({
  token,
  onDone,
}: {
  token: string;
  onDone: () => void;
}) {
  const colors = usePalette();
  return (
    <View style={[shared.card, { backgroundColor: colors.card }]}>
      <Text
        accessibilityRole="header"
        style={[styles.title, { color: colors.text }]}
      >
        Collar token
      </Text>
      <Text style={{ color: colors.warn }}>
        This is the only time the token is shown. Copy it to the collar's
        configuration now (press and hold to select it).
      </Text>
      <Text
        selectable
        style={[
          shared.mono,
          styles.token,
          {
            color: colors.text,
            borderColor: colors.border,
            backgroundColor: colors.background,
          },
        ]}
        testID="device-token"
      >
        {token}
      </Text>
      <Button label="Done, I saved it" onPress={onDone} />
    </View>
  );
}

const styles = StyleSheet.create({
  title: {
    fontSize: 18,
    fontWeight: '600',
  },
  token: {
    borderWidth: 1,
    borderRadius: 8,
    padding: 12,
    fontSize: 14,
  },
});
