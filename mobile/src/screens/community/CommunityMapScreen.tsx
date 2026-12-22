/**
 * The community map: other owners' pets in the visible area, as much of them
 * as their owners share. It opens around the owner's own pets, asks for the
 * pets of whatever area is then on screen, and is kept current by the live
 * WebSocket in between.
 */

import React, { useEffect, useRef, useState } from 'react';
import {
  ActivityIndicator,
  Platform,
  StyleSheet,
  Text,
  View,
} from 'react-native';
import MapView, { PROVIDER_GOOGLE } from 'react-native-maps';
import { useStore } from 'zustand';

import { describeError } from '../../api/client';
import { ErrorState } from '../../components/common/ErrorState';
import { CommunityMarker } from '../../components/map/CommunityMarker';
import { MapToggle } from '../../components/map/MapToggle';
import { formatAgo } from '../../domain/format';
import type { MapRegion } from '../../domain/geo';
import type { CommunityPet, Device } from '../../domain/types';
import { useCommunityPets } from '../../hooks/useCommunityPets';
import { useIsOnline } from '../../hooks/useConnectivity';
import { useDevices, useLatestFixes } from '../../hooks/useDevices';
import { useNow } from '../../hooks/useNow';
import { useServices } from '../../services';
import { usePalette } from '../../ui/theme';

const CAMERA_MS = 500;
/** The first view, about 11 km high: the neighborhood of a pet. */
const HOME_DELTA = 0.1;

const NO_DEVICES: Device[] = [];
const NO_PETS: CommunityPet[] = [];

export function CommunityMapScreen() {
  const colors = usePalette();
  const now = useNow();
  const online = useIsOnline();
  const [lostOnly, setLostOnly] = useState(false);

  const home = useHomeRegion();
  const [initialRegion] = useState(home);
  const [region, setRegion] = useState<MapRegion | null>(initialRegion);
  const [ready, setReady] = useState(false);
  const mapRef = useRef<MapView>(null);
  /** The map is where it should start, or where the person took it. */
  const positioned = useRef(initialRegion !== null);

  useEffect(() => {
    if (ready && home !== null && !positioned.current) {
      positioned.current = true;
      mapRef.current?.animateToRegion(home, CAMERA_MS);
    }
  }, [ready, home]);

  const query = useCommunityPets(region, lostOnly);
  // The pets of the previous filter stay until the reply: apply the new one.
  const pets = (query.data?.pets ?? NO_PETS).filter(
    pet => pet.is_lost || !lostOnly,
  );
  const lost = pets.filter(pet => pet.is_lost).length;
  // Offline, the pets of the previous area stay on the map.
  const loaded = query.data !== undefined && !query.isPlaceholderData;

  return (
    <View style={[styles.screen, { backgroundColor: colors.background }]}>
      <View style={styles.map}>
        <MapView
          ref={mapRef}
          initialRegion={initialRegion ?? undefined}
          onMapReady={() => setReady(true)}
          onPanDrag={() => {
            positioned.current = true;
          }}
          onRegionChangeComplete={setRegion}
          // Apple Maps on iOS (the default provider there).
          provider={Platform.OS === 'android' ? PROVIDER_GOOGLE : undefined}
          style={StyleSheet.absoluteFill}
          testID="community-map"
          toolbarEnabled={false}
        >
          {pets.map(pet => (
            <CommunityMarker
              key={pet.pet_id}
              pet={pet}
              age={formatAgo(pet.recorded_at, now)}
            />
          ))}
        </MapView>
        <MapToggle
          text="Lost only"
          accessibilityLabel="Show only lost pets"
          checked={lostOnly}
          onChange={setLostOnly}
          testID="lost-only-toggle"
        />
      </View>
      <View style={styles.panel}>
        {query.isError || (!online && !loaded) ? (
          <ErrorState
            title="Could not load the community pets"
            reason={describeError(query.error)}
            retrying={query.isFetching}
            onRetry={query.refetch}
            testID="community-error"
          />
        ) : query.data === undefined ? (
          <ActivityIndicator accessibilityLabel="Loading the community pets" />
        ) : (
          <>
            <Text style={{ color: colors.text }} testID="community-summary">
              {describePets(pets.length, lost, lostOnly)}
            </Text>
            {query.data.truncated ? (
              <Text style={{ color: colors.muted }}>
                Only the latest ones are shown. Zoom in to see the rest.
              </Text>
            ) : null}
          </>
        )}
      </View>
    </View>
  );
}

function describePets(count: number, lost: number, lostOnly: boolean): string {
  const kind = lostOnly ? 'lost' : 'community';
  if (count === 0) {
    return `No ${kind} pets in this area.`;
  }
  const total = `${count} ${kind} ${count === 1 ? 'pet' : 'pets'} in this area`;
  return lostOnly || lost === 0 ? total : `${total}, ${lost} lost`;
}

/**
 * Around the pet selected on the map, or else the first one with a fix;
 * `null` until one has loaded.
 */
function useHomeRegion(): MapRegion | null {
  const { mapStore } = useServices();
  const devices = useDevices().data?.devices ?? NO_DEVICES;
  const { fixes, settled } = useLatestFixes(devices);
  const selectedId = useStore(mapStore, state => state.selectedDeviceId);
  if (!settled) {
    return null;
  }
  const selected = devices.findIndex(({ id }) => id === selectedId);
  const point =
    fixes[selected]?.point ?? fixes.find(fix => fix.point)?.point ?? null;
  return (
    point && {
      latitude: point.latitude,
      longitude: point.longitude,
      latitudeDelta: HOME_DELTA,
      longitudeDelta: HOME_DELTA,
    }
  );
}

const styles = StyleSheet.create({
  screen: {
    flex: 1,
  },
  map: {
    flex: 1,
  },
  panel: {
    padding: 12,
    gap: 8,
  },
});
