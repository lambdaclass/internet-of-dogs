/**
 * The first screen: every pet at a glance, the favorites above the others,
 * like "My Pets" on the web dashboard. A pet opens its collar's details, and
 * can ring, become a favorite or be shown on the map from here.
 */

import React from 'react';
import {
  ActivityIndicator,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from 'react-native';
import { useNavigation } from '@react-navigation/native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { describeError } from '../../api/client';
import { ErrorState } from '../../components/common/ErrorState';
import type { PetSummaryProps } from '../../components/device/PetSummary';
import { PetTile } from '../../components/device/PetTile';
import { isDeviceLost, isDeviceOnline } from '../../domain/format';
import type { Device } from '../../domain/types';
import { useIsOnline } from '../../hooks/useConnectivity';
import { useDevices, useLatestFixes } from '../../hooks/useDevices';
import { useNow } from '../../hooks/useNow';
import type { RootNavigation } from '../../navigation/types';
import { useServices } from '../../services';
import { Button, type ButtonBadge } from '../../ui/Button';
import { shared, usePalette } from '../../ui/theme';

const NO_DEVICES: Device[] = [];

export function PetsScreen() {
  const { mapStore } = useServices();
  const navigation = useNavigation<RootNavigation>();
  const colors = usePalette();
  const insets = useSafeAreaInsets();
  const online = useIsOnline();
  const now = useNow();
  const devicesQuery = useDevices();
  const devices = devicesQuery.data?.devices ?? NO_DEVICES;
  const { fixes } = useLatestFixes(devices);

  const pets = devices.map((device, index) => ({
    device,
    fix: fixes[index],
    now,
  }));
  const favorites = pets.filter(({ device }) => device.is_favorite);
  const others = pets.filter(({ device }) => !device.is_favorite);

  const viewMap = () => {
    // The live map, even if a route was being replayed.
    const { mapMode, exitHistory } = mapStore.getState();
    if (mapMode === 'history') {
      exitHistory();
    }
    navigation.navigate('Main', { screen: 'Map' });
  };
  const addPet = () => navigation.navigate('AddDevice');

  return (
    <ScrollView
      style={[shared.screen, { backgroundColor: colors.background }]}
      contentContainerStyle={[styles.content, { paddingTop: insets.top + 16 }]}
      testID="pets-screen"
    >
      <Text
        accessibilityRole="header"
        style={[shared.title, { color: colors.text }]}
      >
        My Pets
      </Text>
      <View style={styles.actions}>
        <View style={styles.action}>
          <Button
            label="View Map"
            badge={mapBadge(pets)}
            variant="secondary"
            onPress={viewMap}
            testID="view-map"
          />
        </View>
        <View style={styles.action}>
          <Button label="+ Add Pet" onPress={addPet} testID="add-pet" />
        </View>
      </View>

      {devicesQuery.data === undefined && (devicesQuery.isError || !online) ? (
        <ErrorState
          title="Could not load your pets"
          reason={describeError(devicesQuery.error)}
          retrying={devicesQuery.isFetching}
          onRetry={devicesQuery.refetch}
          testID="pets-error"
        />
      ) : devicesQuery.isPending ? (
        <ActivityIndicator accessibilityLabel="Loading your pets" />
      ) : pets.length === 0 ? (
        <EmptyPets
          onAddPet={addPet}
          onViewCommunity={() =>
            navigation.navigate('Main', { screen: 'Community' })
          }
        />
      ) : (
        <>
          <PetSection
            title="Favorites"
            pets={favorites}
            testID="favorites-section"
          />
          <PetSection
            title={favorites.length === 0 ? 'All Pets' : 'Other Pets'}
            pets={others}
            testID="pets-section"
          />
        </>
      )}
    </ScrollView>
  );
}

/** `1 lost`, else `2 online`: what there is to see on the map. */
function mapBadge(pets: readonly PetSummaryProps[]): ButtonBadge | undefined {
  const lost = pets.filter(({ device, now }) => isDeviceLost(device, now));
  if (lost.length > 0) {
    return { text: `${lost.length} lost`, urgent: true };
  }
  const online = pets.filter(({ device, fix, now }) =>
    isDeviceOnline(fix?.point?.recorded_at, device.config, now),
  );
  return online.length > 0 ? { text: `${online.length} online` } : undefined;
}

function PetSection({
  title,
  pets,
  testID,
}: {
  title: string;
  pets: readonly PetSummaryProps[];
  testID: string;
}) {
  const colors = usePalette();
  if (pets.length === 0) {
    return null;
  }
  return (
    <View style={styles.section} testID={testID}>
      <Text
        accessibilityRole="header"
        style={[shared.sectionTitle, { color: colors.muted }]}
      >
        {title}
      </Text>
      <View style={styles.grid}>
        {pets.map(pet => (
          <PetTile key={pet.device.id} {...pet} />
        ))}
      </View>
    </View>
  );
}

function EmptyPets({
  onAddPet,
  onViewCommunity,
}: {
  onAddPet: () => void;
  onViewCommunity: () => void;
}) {
  const colors = usePalette();
  return (
    <View
      style={[shared.card, { backgroundColor: colors.card }]}
      testID="pets-empty"
    >
      <Text
        accessibilityRole="header"
        style={[styles.emptyTitle, { color: colors.text }]}
      >
        No pets yet
      </Text>
      <Text style={{ color: colors.muted }}>
        Add your first pet and link its GPS collar to see its battery and
        location here.
      </Text>
      <Button label="+ Add Pet" onPress={onAddPet} testID="empty-add-pet" />
      <Button
        label="View Community Map"
        variant="secondary"
        onPress={onViewCommunity}
        testID="empty-view-community"
      />
    </View>
  );
}

const styles = StyleSheet.create({
  content: {
    padding: 16,
    gap: 16,
  },
  actions: {
    flexDirection: 'row',
    gap: 8,
  },
  action: {
    flex: 1,
  },
  section: {
    gap: 10,
  },
  grid: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    gap: 12,
  },
  emptyTitle: {
    fontSize: 18,
    fontWeight: '700',
  },
});
