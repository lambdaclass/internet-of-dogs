/**
 * The map: every pet's latest fix, kept current by the live WebSocket
 * through the TanStack Query cache, with a camera that follows the selected
 * pet, or goes to the person when they ask, and a strip of pets below. In
 * history mode it shows one pet's route instead, and `HistoryPlaybackSheet`
 * takes the place of the strip.
 */

import React, { useEffect, useRef, useState } from 'react';
import {
  ActivityIndicator,
  Platform,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from 'react-native';
import { useNavigation } from '@react-navigation/native';
import MapView, { PROVIDER_GOOGLE } from 'react-native-maps';
import { useStore } from 'zustand';

import { describeError } from '../../api/client';
import { ErrorState } from '../../components/common/ErrorState';
import { PetCard } from '../../components/device/PetCard';
import { CenterOnMeButton } from '../../components/map/CenterOnMeButton';
import { MapToggle } from '../../components/map/MapToggle';
import { PetMarker } from '../../components/map/PetMarker';
import { PlaybackMarker } from '../../components/map/PlaybackMarker';
import { RoutePolyline } from '../../components/map/RoutePolyline';
import {
  isDeviceLost,
  isDeviceOnline,
  isLowBattery,
} from '../../domain/format';
import { boundsForCoordinates } from '../../domain/geo';
import type { Device, TelemetryPoint } from '../../domain/types';
import { useCenterOnMe } from '../../hooks/useCenterOnMe';
import { useIsOnline } from '../../hooks/useConnectivity';
import {
  useDevices,
  useLatestFixes,
  type LatestFixes,
} from '../../hooks/useDevices';
import { useHistoryRoute } from '../../hooks/useHistoryRoute';
import { useNow } from '../../hooks/useNow';
import type { RootNavigation } from '../../navigation/types';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { usePalette } from '../../ui/theme';
import { HistoryPlaybackSheet } from './HistoryPlaybackSheet';

const CAMERA_MS = 500;

const NO_DEVICES: Device[] = [];

export function LiveMapScreen() {
  const { mapStore } = useServices();
  const colors = usePalette();
  const now = useNow();
  const online = useIsOnline();
  const isHistory = useStore(mapStore, state => state.mapMode === 'history');
  const followMode = useStore(mapStore, state => state.followMode);
  const chosenId = useStore(mapStore, state => state.selectedDeviceId);

  const devicesQuery = useDevices();
  const devices = devicesQuery.data?.devices ?? NO_DEVICES;
  const latest = useLatestFixes(devices);

  // Until a pet is chosen (or once it is gone), the live map shows the first.
  const chosen = devices.find(device => device.id === chosenId);
  const selected = chosen ?? (isHistory ? undefined : devices[0]);

  const route = useHistoryRoute(isHistory ? selected?.id ?? null : null);
  const routePoints = route.data?.points;

  // The pet being replayed was deleted: there is no route to show.
  const replayedIsGone =
    isHistory && devicesQuery.data !== undefined && chosen === undefined;
  useEffect(() => {
    if (replayedIsGone) {
      mapStore.getState().exitHistory();
    }
  }, [replayedIsGone, mapStore]);

  const { mapRef, onMapReady } = useCamera({
    following: followMode && !isHistory,
    fixes: latest,
    selectedIndex: selected === undefined ? -1 : devices.indexOf(selected),
    routePoints,
  });

  const { userLocationGranted, locating, centerOnMe } = useCenterOnMe(
    coordinate => {
      // Or the pet's next fix would take the camera back.
      mapStore.getState().setFollowMode(false);
      const region = boundsForCoordinates([coordinate]);
      if (region !== null) {
        mapRef.current?.animateToRegion(region, CAMERA_MS);
      }
    },
  );

  return (
    <View style={[styles.screen, { backgroundColor: colors.background }]}>
      <View style={styles.map}>
        <MapView
          ref={mapRef}
          onMapReady={onMapReady}
          // Fires only for the person's own gestures, not for camera moves.
          onPanDrag={() => mapStore.getState().setFollowMode(false)}
          // Apple Maps on iOS (the default provider there).
          provider={Platform.OS === 'android' ? PROVIDER_GOOGLE : undefined}
          showsUserLocation={userLocationGranted}
          // Google's own button: `CenterOnMeButton` does the same.
          showsMyLocationButton={false}
          style={StyleSheet.absoluteFill}
          testID="map"
          toolbarEnabled={false}
        >
          {isHistory
            ? routePoints !== undefined && (
                <>
                  <RoutePolyline points={routePoints} />
                  <PlaybackMarker points={routePoints} />
                </>
              )
            : devices.map((device, index) => {
                const point = latest.fixes[index]?.point;
                return point ? (
                  <PetMarker
                    key={device.id}
                    deviceId={device.id}
                    name={device.name}
                    latitude={point.latitude}
                    longitude={point.longitude}
                    trackingMode={device.config.tracking_mode}
                    online={isDeviceOnline(
                      point.recorded_at,
                      device.config,
                      now,
                    )}
                    lowBattery={isLowBattery(
                      point.battery_pct,
                      device.battery_tier,
                    )}
                    lost={isDeviceLost(device, now)}
                    selected={device === selected}
                    onSelect={mapStore.getState().selectDevice}
                  />
                ) : null;
              })}
        </MapView>
        <CenterOnMeButton locating={locating} onPress={centerOnMe} />
        {isHistory ? null : (
          <MapToggle
            text={followMode ? 'Following' : 'Follow'}
            accessibilityLabel="Follow the selected pet"
            checked={followMode}
            onChange={mapStore.getState().setFollowMode}
            testID="follow-toggle"
          />
        )}
      </View>
      <View style={{ backgroundColor: colors.background }}>
        {isHistory && selected !== undefined ? (
          <HistoryPlaybackSheet deviceId={selected.id} name={selected.name} />
        ) : devicesQuery.data === undefined &&
          (devicesQuery.isError || !online) ? (
          <View style={styles.panel}>
            <ErrorState
              title="Could not load your pets"
              reason={describeError(devicesQuery.error)}
              retrying={devicesQuery.isFetching}
              onRetry={devicesQuery.refetch}
              testID="pets-error"
            />
          </View>
        ) : devicesQuery.isPending ? (
          <ActivityIndicator
            accessibilityLabel="Loading your pets"
            style={styles.panel}
          />
        ) : (
          <PetStrip
            devices={devices}
            latest={latest}
            now={now}
            selected={selected}
          />
        )}
      </View>
    </View>
  );
}

/**
 * Moves the map's camera: first to the selected pet (or to every pet, while
 * the selected one has no fix), then along with it while `following`, and
 * around a route when one loads.
 */
function useCamera({
  following,
  fixes,
  selectedIndex,
  routePoints,
}: {
  following: boolean;
  fixes: LatestFixes;
  selectedIndex: number;
  routePoints: readonly TelemetryPoint[] | undefined;
}) {
  const mapRef = useRef<MapView>(null);
  const [ready, setReady] = useState(false);
  /** Whether the camera is at the pets' zoom level, so following only pans. */
  const zoomedToPets = useRef(false);

  const target = fixes.fixes[selectedIndex]?.point;
  const latitude = target?.latitude;
  const longitude = target?.longitude;

  // Before the effect that zooms: on the first fix only that one may act.
  useEffect(() => {
    if (
      following &&
      zoomedToPets.current &&
      latitude !== undefined &&
      longitude !== undefined
    ) {
      mapRef.current?.animateCamera(
        { center: { latitude, longitude } },
        { duration: CAMERA_MS },
      );
    }
  }, [following, latitude, longitude]);

  useEffect(() => {
    if (!ready || !following || !fixes.settled || zoomedToPets.current) {
      return;
    }
    const region = boundsForCoordinates(
      target
        ? [target]
        : fixes.fixes.flatMap(({ point }) => (point ? [point] : [])),
    );
    if (region !== null) {
      zoomedToPets.current = true;
      mapRef.current?.animateToRegion(region, CAMERA_MS);
    }
  }, [ready, following, fixes, target]);

  useEffect(() => {
    const region = boundsForCoordinates(routePoints ?? []);
    if (ready && region !== null) {
      // Back on the live map, the pet needs its own zoom level again.
      zoomedToPets.current = false;
      mapRef.current?.animateToRegion(region, CAMERA_MS);
    }
  }, [ready, routePoints]);

  return { mapRef, onMapReady: () => setReady(true) };
}

function PetStrip({
  devices,
  latest,
  now,
  selected,
}: {
  devices: readonly Device[];
  latest: LatestFixes;
  now: number;
  selected: Device | undefined;
}) {
  const { mapStore } = useServices();
  const navigation = useNavigation<RootNavigation>();
  const colors = usePalette();

  return (
    <View style={styles.panel}>
      {selected === undefined ? (
        <Text style={{ color: colors.muted }} testID="devices-empty">
          No pets yet. Add a collar to see it on the map.
        </Text>
      ) : (
        <ScrollView
          horizontal
          contentContainerStyle={styles.cards}
          showsHorizontalScrollIndicator={false}
        >
          {devices.map((device, index) => (
            <PetCard
              key={device.id}
              device={device}
              fix={latest.fixes[index]}
              now={now}
              selected={device === selected}
              onSelect={mapStore.getState().selectDevice}
            />
          ))}
        </ScrollView>
      )}
      <View style={styles.actions}>
        {selected === undefined ? null : (
          <>
            <View style={styles.action}>
              <Button
                label="Details"
                variant="secondary"
                onPress={() =>
                  navigation.navigate('DeviceDetail', {
                    deviceId: selected.id,
                  })
                }
                testID="open-details"
              />
            </View>
            <View style={styles.action}>
              <Button
                label="History"
                variant="secondary"
                onPress={() => mapStore.getState().enterHistory(selected.id)}
                testID="open-history"
              />
            </View>
          </>
        )}
        <View style={styles.action}>
          <Button
            label="+ Add Collar"
            variant={selected === undefined ? 'primary' : 'secondary'}
            onPress={() => navigation.navigate('AddDevice')}
            testID="open-add-collar"
          />
        </View>
      </View>
    </View>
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
    gap: 12,
  },
  cards: {
    gap: 10,
  },
  actions: {
    flexDirection: 'row',
    gap: 8,
  },
  action: {
    flexGrow: 1,
  },
});
