/**
 * The signed-in account and its public handle, the live-updates connection,
 * push notifications, and signing out.
 */

import React, { useState, useSyncExternalStore } from 'react';
import {
  Linking,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from 'react-native';
import { useMutation } from '@tanstack/react-query';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { useStore } from 'zustand';

import { describeError } from '../../api/client';
import type { PushState } from '../../api/pushNotifications';
import type { ConnectionStatus } from '../../api/ws';
import { COMMUNITY_HANDLE_MAX_LENGTH } from '../../domain/limits';
import type { Owner } from '../../domain/types';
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
      keyboardShouldPersistTaps="handled"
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

      {owner !== null ? <CommunityHandleSection owner={owner} /> : null}
      <NotificationsSection />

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

/** The optional name shown to other owners next to the account's pets. */
function CommunityHandleSection({ owner }: { owner: Owner }) {
  const { authStore } = useServices();
  const colors = usePalette();
  const saved = owner.community_handle ?? '';
  /** What is being typed; `null` shows the saved handle. */
  const [draft, setDraft] = useState<string | null>(null);
  const save = useMutation({
    mutationFn: (community_handle: string | null) =>
      authStore.getState().updateProfile({ community_handle }),
    onSuccess: () => setDraft(null),
  });

  const handle = (draft ?? saved).trim();
  // Code points, as the backend counts them.
  const tooLong = [...handle].length > COMMUNITY_HANDLE_MAX_LENGTH;

  return (
    <View style={[shared.card, { backgroundColor: colors.card }]}>
      <Text style={[shared.sectionTitle, { color: colors.muted }]}>
        Community handle
      </Text>
      <Text style={{ color: colors.muted }}>
        Shown to other owners next to your pets on the community map. Without
        one they see only your pets' names.
      </Text>
      <TextInput
        accessibilityLabel="Community handle"
        autoCapitalize="none"
        autoCorrect={false}
        editable={!save.isPending}
        onChangeText={setDraft}
        placeholder="Not set"
        placeholderTextColor={colors.muted}
        style={[
          shared.input,
          { color: colors.text, borderColor: colors.border },
        ]}
        value={draft ?? saved}
      />
      {tooLong ? (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          The handle can have at most {COMMUNITY_HANDLE_MAX_LENGTH} characters.
        </Text>
      ) : save.isError ? (
        <Text accessibilityRole="alert" style={{ color: colors.error }}>
          Could not save the handle: {describeError(save.error)}
        </Text>
      ) : null}
      <Button
        label="Save Handle"
        busy={save.isPending}
        disabled={tooLong || handle === saved}
        // A blank handle clears it; the API wants an explicit `null`.
        onPress={() => save.mutate(handle === '' ? null : handle)}
      />
      {saved === '' ? null : (
        <Button
          label="Remove Handle"
          variant="secondary"
          disabled={save.isPending}
          onPress={() => save.mutate(null)}
        />
      )}
    </View>
  );
}

function describePush({ status, error }: PushState): string {
  switch (status) {
    case 'idle':
      return 'Off.';
    case 'registering':
      return 'Setting up…';
    case 'registered':
      return 'On. This phone gets an alert when a pet leaves or enters a safe zone, and when a collar runs low on battery.';
    case 'denied':
      return 'Off. Allow notifications for this app to get safe zone and battery alerts.';
    case 'unavailable':
      return 'Not available in this version of the app. Alerts still show up in the Alerts tab.';
    case 'error':
      return `Could not turn them on: ${error}`;
  }
}

function NotificationsSection() {
  const { push } = useServices();
  const colors = usePalette();
  const state = useStore(push.store);
  const { status } = state;

  return (
    <View style={[shared.card, { backgroundColor: colors.card }]}>
      <Text style={[shared.sectionTitle, { color: colors.muted }]}>
        Push notifications
      </Text>
      <Text
        style={{ color: status === 'error' ? colors.error : colors.text }}
        testID="push-status"
      >
        {describePush(state)}
      </Text>
      {status === 'denied' || status === 'error' ? (
        <Button
          label="Try Again"
          variant="secondary"
          onPress={() => push.register('always')}
        />
      ) : null}
      {status === 'denied' ? (
        // The system asks only once or twice; after that, only here.
        <Button
          label="Open System Settings"
          variant="secondary"
          onPress={() => Linking.openSettings()}
        />
      ) : null}
    </View>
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
