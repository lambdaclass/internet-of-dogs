/** Register a collar, then show its upload token, which only this reply carries. */

import React, { useState } from 'react';
import { ScrollView, Text, TextInput } from 'react-native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { describeError } from '../../api/client';
import { applyWsEvent } from '../../api/wsCacheSync';
import { TokenReveal } from '../../components/device/TokenReveal';
import type { RootStackParamList } from '../../navigation/types';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { shared, usePalette } from '../../ui/theme';

type Props = NativeStackScreenProps<RootStackParamList, 'AddDevice'>;

export function AddDeviceScreen({ navigation }: Props) {
  const { api, mapStore } = useServices();
  const queryClient = useQueryClient();
  const colors = usePalette();
  const insets = useSafeAreaInsets();
  const [name, setName] = useState('');
  const [hardwareId, setHardwareId] = useState('');
  const [token, setToken] = useState<string | null>(null);

  const create = useMutation({
    mutationFn: async () => {
      const { device_token, ...device } = await api.createDevice({
        name: name.trim(),
        hardware_id: hardwareId.trim(),
      });
      // Only the screen's state holds the token: neither the device list nor
      // the mutation cache may keep the secret.
      setToken(device_token);
      return device;
    },
    onSuccess: device => {
      applyWsEvent(queryClient, { type: 'device_created', device });
      mapStore.getState().selectDevice(device.id);
    },
  });

  const incomplete = name.trim() === '' || hardwareId.trim() === '';
  const inputStyle = [
    shared.input,
    {
      color: colors.text,
      borderColor: colors.border,
      backgroundColor: colors.card,
    },
  ];

  return (
    <ScrollView
      automaticallyAdjustKeyboardInsets
      keyboardShouldPersistTaps="handled"
      style={[shared.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={[
        shared.content,
        { paddingBottom: insets.bottom + 24 },
      ]}
    >
      {token !== null ? (
        <TokenReveal token={token} onDone={() => navigation.goBack()} />
      ) : (
        <>
          <Text style={{ color: colors.text }}>Pet name</Text>
          <TextInput
            accessibilityLabel="Pet name"
            autoCapitalize="words"
            editable={!create.isPending}
            onChangeText={setName}
            placeholder="Luna"
            placeholderTextColor={colors.muted}
            style={inputStyle}
            testID="collar-name-input"
            value={name}
          />
          <Text style={{ color: colors.text }}>Hardware ID</Text>
          <TextInput
            accessibilityLabel="Hardware ID"
            autoCapitalize="none"
            autoCorrect={false}
            editable={!create.isPending}
            onChangeText={setHardwareId}
            placeholder="collar-001"
            placeholderTextColor={colors.muted}
            style={inputStyle}
            testID="hardware-id-input"
            value={hardwareId}
          />
          <Text style={[shared.small, { color: colors.muted }]}>
            A name for the collar itself, different for every collar.
          </Text>
          {create.isError ? (
            <Text accessibilityRole="alert" style={{ color: colors.error }}>
              Could not add the collar: {describeError(create.error)}
            </Text>
          ) : null}
          <Button
            label="Add Collar"
            busy={create.isPending}
            disabled={incomplete}
            onPress={() => create.mutate()}
            testID="add-collar"
          />
        </>
      )}
    </ScrollView>
  );
}
