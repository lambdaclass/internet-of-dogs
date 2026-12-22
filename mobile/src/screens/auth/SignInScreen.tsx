/**
 * Sign-in: Google and Apple (the providers the server has configured, run
 * in the system browser), plus the one-click demo accounts of `DEMO_MODE`
 * and the development sign-in of `DEV_AUTH_ENABLED` when the server
 * reports them (`GET /api/v1/auth/providers`).
 */

import React, { useState } from 'react';
import {
  ActivityIndicator,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { useQuery } from '@tanstack/react-query';
import { useStore } from 'zustand';

import { ApiError, describeError } from '../../api/client';
import { providerDisplayName } from '../../api/oauth';
import { queryKeys } from '../../api/queryKeys';
import { ErrorState } from '../../components/common/ErrorState';
import type { AuthProviderName, DemoAccount } from '../../domain/types';
import { useIsOnline } from '../../hooks/useConnectivity';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { shared, usePalette, type Palette } from '../../ui/theme';

function describeLoadFailure(error: unknown, baseUrl: string): string {
  if (error instanceof ApiError && !error.isConnectivity) {
    return `The server at ${baseUrl} answered: ${error.message}`;
  }
  return `Could not reach the server at ${baseUrl}.`;
}

export function SignInScreen() {
  const { api, authStore, client } = useServices();
  const colors = usePalette();
  const insets = useSafeAreaInsets();
  const pending = useStore(authStore, state => state.pending);
  const error = useStore(authStore, state => state.error);
  const online = useIsOnline();

  const providers = useQuery({
    queryKey: queryKeys.providers,
    queryFn: api.providers,
  });
  const options = providers.data;
  const noMethods =
    options !== undefined &&
    options.providers.length === 0 &&
    !options.demo_mode &&
    !options.dev_auth_enabled;

  return (
    <ScrollView
      style={[shared.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={[
        shared.content,
        {
          paddingTop: insets.top + 24,
          paddingBottom: insets.bottom + 24,
          paddingLeft: insets.left + 24,
          paddingRight: insets.right + 24,
        },
      ]}
      keyboardShouldPersistTaps="handled"
    >
      <Text
        accessibilityRole="header"
        style={[shared.title, { color: colors.text }]}
      >
        Internet of Dogs
      </Text>
      <Text style={[shared.subtitle, { color: colors.muted }]}>
        Sign in to follow your pets live.
      </Text>

      {error !== null ? (
        <Text
          accessibilityRole="alert"
          style={{ color: colors.error }}
          testID="auth-error"
        >
          {error}
        </Text>
      ) : null}

      {providers.isError || (!online && options === undefined) ? (
        <ErrorState
          title="Could not load the sign-in options"
          reason={describeLoadFailure(providers.error, client.baseUrl)}
          retrying={providers.isFetching}
          onRetry={providers.refetch}
          testID="providers-error"
        />
      ) : providers.isPending ? (
        <View style={styles.row}>
          <ActivityIndicator />
          <Text style={{ color: colors.muted }}>Loading sign-in options…</Text>
        </View>
      ) : null}

      {options?.providers.map((provider: AuthProviderName) => (
        <Button
          key={provider}
          label={`Continue with ${providerDisplayName(provider)}`}
          busy={pending === provider}
          disabled={pending !== null}
          onPress={() => authStore.getState().signInWithOAuth(provider)}
          testID={`sign-in-${provider}`}
        />
      ))}

      {noMethods ? (
        <Text style={{ color: colors.muted }}>
          This server has no sign-in method configured.
        </Text>
      ) : null}

      {options?.demo_mode ? <DemoAccounts colors={colors} /> : null}
      {options?.dev_auth_enabled ? <DevSignIn colors={colors} /> : null}

      <Text style={[shared.small, { color: colors.muted }]}>
        Server: <Text style={shared.mono}>{client.baseUrl}</Text>
      </Text>
    </ScrollView>
  );
}

function DemoAccounts({ colors }: { colors: Palette }) {
  const { api, authStore } = useServices();
  const pending = useStore(authStore, state => state.pending);
  const online = useIsOnline();
  const accounts = useQuery({
    queryKey: queryKeys.demoAccounts,
    queryFn: api.demoAccounts,
  });
  const busy = pending !== null;

  return (
    <View
      style={[shared.card, { backgroundColor: colors.card }]}
      testID="demo-accounts"
    >
      <Text style={[shared.sectionTitle, { color: colors.muted }]}>
        Demo Accounts
      </Text>
      {accounts.isError || (!online && accounts.data === undefined) ? (
        <ErrorState
          title="Could not load the demo accounts"
          reason={describeError(accounts.error)}
          retrying={accounts.isFetching}
          onRetry={accounts.refetch}
          testID="demo-accounts-error"
        />
      ) : accounts.isPending ? (
        <ActivityIndicator />
      ) : null}
      {accounts.data?.accounts.length === 0 ? (
        <Text style={{ color: colors.muted }}>No demo accounts yet.</Text>
      ) : null}
      {accounts.data?.accounts.map((account: DemoAccount) => (
        <Pressable
          key={account.email}
          accessibilityRole="button"
          accessibilityLabel={`Sign in as ${account.display_name}`}
          accessibilityState={{ disabled: busy, busy: pending === 'demo' }}
          disabled={busy}
          onPress={() => authStore.getState().signInWithDemo(account.email)}
          style={({ pressed }) => [
            styles.account,
            { opacity: pressed || busy ? 0.6 : 1 },
          ]}
          testID={`demo-account-${account.email}`}
        >
          <Text style={[styles.accountName, { color: colors.text }]}>
            {account.display_name}
            {account.role === 'admin' ? ' · admin' : ''}
          </Text>
          <Text style={[shared.small, { color: colors.muted }]}>
            {account.email} · {account.pet_count}{' '}
            {account.pet_count === 1 ? 'pet' : 'pets'}
          </Text>
        </Pressable>
      ))}
    </View>
  );
}

function DevSignIn({ colors }: { colors: Palette }) {
  const { authStore } = useServices();
  const pending = useStore(authStore, state => state.pending);
  const [email, setEmail] = useState('');
  const [displayName, setDisplayName] = useState('');
  const inputStyle = [
    shared.input,
    { borderColor: colors.border, color: colors.text },
  ];

  return (
    <View
      style={[shared.card, { backgroundColor: colors.card }]}
      testID="dev-sign-in"
    >
      <Text style={[shared.sectionTitle, { color: colors.muted }]}>
        Dev Sign-in
      </Text>
      <TextInput
        accessibilityLabel="Email"
        autoCapitalize="none"
        autoComplete="email"
        autoCorrect={false}
        keyboardType="email-address"
        onChangeText={setEmail}
        placeholder="you@example.com"
        placeholderTextColor={colors.muted}
        style={inputStyle}
        testID="dev-email"
        value={email}
      />
      <TextInput
        accessibilityLabel="Display name (optional)"
        onChangeText={setDisplayName}
        placeholder="Display name (optional)"
        placeholderTextColor={colors.muted}
        style={inputStyle}
        testID="dev-display-name"
        value={displayName}
      />
      <Button
        label="Sign in (dev)"
        busy={pending === 'dev'}
        disabled={pending !== null || email.trim() === ''}
        onPress={() => authStore.getState().signInWithDev(email, displayName)}
        testID="dev-sign-in-button"
      />
    </View>
  );
}

const styles = StyleSheet.create({
  row: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  account: {
    paddingVertical: 8,
  },
  accountName: {
    fontSize: 16,
    fontWeight: '600',
  },
});
