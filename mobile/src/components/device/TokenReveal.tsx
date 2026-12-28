import React, { useEffect, useState } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import Clipboard from '@react-native-clipboard/clipboard';

import { Button } from '../../ui/Button';
import { shared, usePalette } from '../../ui/theme';

/** How long the button says that the token was copied. */
const COPIED_MS = 2000;

/**
 * A new collar token (`ptk_...`), which the server never shows again. It goes
 * to the phone's clipboard only when the person asks for it; the text can be
 * selected too. The caller keeps the token only in component state and forgets
 * it on `onDone`.
 */
export function TokenReveal({
  token,
  onDone,
}: {
  token: string;
  onDone: () => void;
}) {
  const colors = usePalette();
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) {
      return undefined;
    }
    const timer = setTimeout(() => setCopied(false), COPIED_MS);
    return () => clearTimeout(timer);
  }, [copied]);

  const copy = () => {
    Clipboard.setString(token);
    setCopied(true);
  };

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
        configuration now.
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
      <Button
        label={copied ? 'Copied' : 'Copy token'}
        accessibilityLabel={copied ? 'Token copied' : 'Copy token'}
        variant="secondary"
        onPress={copy}
        testID="copy-token"
      />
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
