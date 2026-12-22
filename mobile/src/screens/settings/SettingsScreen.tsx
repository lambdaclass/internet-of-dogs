/** The signed-in account, the live-updates connection, and signing out. */

import React, { useSyncExternalStore } from 'react';
import { ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { useStore } from 'zustand';

import type { ConnectionStatus } from '../../api/ws';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { shared, usePalette, type Palette } from '../../ui/theme';

const STATUS_LABELS: Record<ConnectionStatus, string> = {
  connected: 'Live',
  connecting: 'Connecting…',
  reconnecting: 'Reconnecting…',
  disconnected: 'Offline',
};

function statusColor(status: ConnectionStatus, colors: Palette): string {
  switch (status) {
    case 'connected':
      return colors.ok;
    case 'connecting':
    case 'reconnecting':
      return colors.warn;
    case 'disconnected':
      return colors.error;
  }
}

export function SettingsScreen() {
  const { authStore, liveSocket } = useServices();
  const colors = usePalette();
  const insets = useSafeAreaInsets();
  const owner = useStore(authStore, state => state.owner);
  const error = useStore(authStore, state => state.error);
  const pending = useStore(authStore, state => state.pending);
  const status = useSyncExternalStore(
    liveSocket.onStatusChange,
    liveSocket.getStatus,
  );

  return (
    <ScrollView
      style={[shared.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={[
        shared.content,
        {
          paddingTop: insets.top + 24,
          paddingLeft: insets.left + 24,
          paddingRight: insets.right + 24,
        },
      ]}
    >
      <View style={styles.header}>
        <Text
          accessibilityRole="header"
          style={[shared.title, styles.grow, { color: colors.text }]}
        >
          Settings
        </Text>
        <View
          accessible
          accessibilityLabel={`Live updates: ${STATUS_LABELS[status]}`}
          style={styles.badge}
          testID="ws-status"
        >
          <View
            style={[
              styles.dot,
              { backgroundColor: statusColor(status, colors) },
            ]}
          />
          <Text style={{ color: colors.muted }}>{STATUS_LABELS[status]}</Text>
        </View>
      </View>

      <View style={[shared.card, { backgroundColor: colors.card }]}>
        {owner !== null ? (
          <>
            <Text
              style={[styles.ownerName, { color: colors.text }]}
              testID="owner-name"
            >
              {owner.display_name}
            </Text>
            <Text style={{ color: colors.muted }} testID="owner-email">
              {owner.email}
              {owner.role === 'admin' ? ' · admin' : ''}
            </Text>
          </>
        ) : (
          <Text style={{ color: colors.muted }}>
            Signed in. Your account has not loaded yet.
          </Text>
        )}
        {error !== null ? (
          <View style={styles.stack}>
            <Text
              accessibilityRole="alert"
              style={{ color: colors.error }}
              testID="session-error"
            >
              {error}
            </Text>
            <Button
              label="Retry"
              variant="secondary"
              onPress={() => authStore.getState().verifySession()}
            />
          </View>
        ) : null}
      </View>

      <Button
        label="Sign out"
        variant="secondary"
        busy={pending === 'sign_out'}
        onPress={() => authStore.getState().signOut()}
        testID="sign-out"
      />
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  header: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 12,
  },
  grow: {
    flex: 1,
  },
  badge: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 6,
  },
  dot: {
    width: 10,
    height: 10,
    borderRadius: 5,
  },
  ownerName: {
    fontSize: 18,
    fontWeight: '600',
  },
  stack: {
    gap: 8,
  },
});
