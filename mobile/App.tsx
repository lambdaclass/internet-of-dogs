/**
 * Internet of Dogs mobile app: M0 bootstrap screen.
 *
 * Shows the build configuration and checks that the backend answers
 * `GET /health`. Navigation, sign-in and the map replace it from M1 on
 * (docs/mobile-app-plan.md).
 *
 * @format
 */

import React, { useCallback, useState } from 'react';
import {
  ActivityIndicator,
  Platform,
  Pressable,
  ScrollView,
  StatusBar,
  StyleSheet,
  Text,
  useColorScheme,
  View,
} from 'react-native';
import {
  SafeAreaProvider,
  useSafeAreaInsets,
} from 'react-native-safe-area-context';

import { ApiError } from './src/api/client';
import { api } from './src/api/endpoints';
import { config } from './src/config';
import type { HealthStatus } from './src/domain/types';

type HealthCheck =
  | { state: 'idle' }
  | { state: 'checking' }
  | { state: 'done'; health: HealthStatus }
  | { state: 'failed'; message: string };

function describeFailure(error: unknown): string {
  if (error instanceof ApiError) {
    return error.kind === 'http'
      ? `HTTP ${error.status}: ${error.message}`
      : error.message;
  }
  return error instanceof Error ? error.message : String(error);
}

function App() {
  const isDarkMode = useColorScheme() === 'dark';

  return (
    <SafeAreaProvider>
      <StatusBar barStyle={isDarkMode ? 'light-content' : 'dark-content'} />
      <BootstrapScreen isDarkMode={isDarkMode} />
    </SafeAreaProvider>
  );
}

function BootstrapScreen({ isDarkMode }: { isDarkMode: boolean }) {
  const [check, setCheck] = useState<HealthCheck>({ state: 'idle' });
  const insets = useSafeAreaInsets();
  const colors = isDarkMode ? darkColors : lightColors;

  const runHealthCheck = useCallback(async () => {
    setCheck({ state: 'checking' });
    try {
      setCheck({ state: 'done', health: await api.health() });
    } catch (error) {
      setCheck({ state: 'failed', message: describeFailure(error) });
    }
  }, []);

  const checking = check.state === 'checking';

  return (
    <View
      style={[
        styles.root,
        {
          backgroundColor: colors.background,
          paddingTop: insets.top,
          paddingBottom: insets.bottom,
          paddingLeft: insets.left,
          paddingRight: insets.right,
        },
      ]}
    >
      <ScrollView contentContainerStyle={styles.content}>
        <Text
          accessibilityRole="header"
          style={[styles.title, { color: colors.text }]}
        >
          Internet of Dogs
        </Text>
        <Text style={[styles.subtitle, { color: colors.muted }]}>
          Mobile app · M0 bootstrap
        </Text>

        <View style={[styles.card, { backgroundColor: colors.card }]}>
          <ConfigRow label="Platform" value={Platform.OS} colors={colors} />
          <ConfigRow
            label="API base URL"
            value={config.apiBaseUrl}
            note={
              config.apiBaseUrlSource === 'env'
                ? 'from API_BASE_URL'
                : 'development default'
            }
            testID="config-api-base-url"
            colors={colors}
          />
          <ConfigRow
            label="WebSocket base URL"
            value={config.wsBaseUrl}
            testID="config-ws-base-url"
            colors={colors}
          />
          <ConfigRow
            label="Google Maps API key"
            value={config.googleMapsApiKey ? 'configured' : 'not set'}
            colors={colors}
          />
        </View>

        <Pressable
          accessibilityRole="button"
          accessibilityState={{ disabled: checking, busy: checking }}
          disabled={checking}
          onPress={runHealthCheck}
          style={({ pressed }) => [
            styles.button,
            { opacity: pressed || checking ? 0.6 : 1 },
          ]}
          testID="health-check-button"
        >
          <Text style={styles.buttonText}>Check /health</Text>
        </Pressable>

        <HealthResult check={check} colors={colors} />
      </ScrollView>
    </View>
  );
}

function ConfigRow({
  label,
  value,
  note,
  testID,
  colors,
}: {
  label: string;
  value: string;
  note?: string;
  testID?: string;
  colors: Palette;
}) {
  return (
    <View style={styles.row}>
      <Text style={[styles.rowLabel, { color: colors.muted }]}>{label}</Text>
      <Text
        selectable
        style={[styles.rowValue, { color: colors.text }]}
        testID={testID}
      >
        {value}
      </Text>
      {note ? (
        <Text style={[styles.rowNote, { color: colors.muted }]}>{note}</Text>
      ) : null}
    </View>
  );
}

function HealthResult({
  check,
  colors,
}: {
  check: HealthCheck;
  colors: Palette;
}) {
  switch (check.state) {
    case 'idle':
      return (
        <Text
          style={[styles.status, { color: colors.muted }]}
          testID="health-status"
        >
          Not checked yet.
        </Text>
      );
    case 'checking':
      return (
        <View style={styles.checking}>
          <ActivityIndicator />
          <Text
            style={[styles.status, { color: colors.muted }]}
            testID="health-status"
          >
            Checking…
          </Text>
        </View>
      );
    case 'done':
      return check.health.status === 'ok' ? (
        <Text
          style={[styles.status, { color: colors.ok }]}
          testID="health-status"
        >
          Backend OK · database {check.health.database}
        </Text>
      ) : (
        <Text
          style={[styles.status, { color: colors.warn }]}
          testID="health-status"
        >
          Backend degraded · database {check.health.database}
        </Text>
      );
    case 'failed':
      return (
        <Text
          style={[styles.status, { color: colors.error }]}
          testID="health-status"
        >
          Backend unreachable · {check.message}
        </Text>
      );
  }
}

interface Palette {
  background: string;
  card: string;
  text: string;
  muted: string;
  ok: string;
  warn: string;
  error: string;
}

const lightColors: Palette = {
  background: '#f4f5f7',
  card: '#ffffff',
  text: '#16181d',
  muted: '#5c6370',
  ok: '#1b7f3b',
  warn: '#9a6700',
  error: '#b42318',
};

const darkColors: Palette = {
  background: '#101215',
  card: '#1b1e24',
  text: '#f1f3f5',
  muted: '#9aa3ad',
  ok: '#4ade80',
  warn: '#facc15',
  error: '#f87171',
};

const styles = StyleSheet.create({
  root: {
    flex: 1,
  },
  content: {
    padding: 24,
    gap: 16,
  },
  title: {
    fontSize: 28,
    fontWeight: '700',
  },
  subtitle: {
    fontSize: 15,
    marginTop: -8,
  },
  card: {
    borderRadius: 12,
    padding: 16,
    gap: 14,
  },
  row: {
    gap: 2,
  },
  rowLabel: {
    fontSize: 12,
    fontWeight: '600',
    textTransform: 'uppercase',
    letterSpacing: 0.5,
  },
  rowValue: {
    fontSize: 15,
    fontFamily: Platform.select({ ios: 'Menlo', default: 'monospace' }),
  },
  rowNote: {
    fontSize: 12,
  },
  button: {
    backgroundColor: '#2563eb',
    borderRadius: 10,
    paddingVertical: 14,
    alignItems: 'center',
  },
  buttonText: {
    color: '#ffffff',
    fontSize: 16,
    fontWeight: '600',
  },
  checking: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  status: {
    fontSize: 15,
  },
});

export default App;
