/**
 * The community map: other owners' pets in the visible area, as much of them
 * as their owners share, and the reports of lost and found dogs that wear no
 * collar. It opens around the owner's own pets and asks for whatever area is
 * then on screen. In between, the live WebSocket keeps the pets current; it
 * says nothing about reports.
 */

import React, { useEffect, useRef, useState } from 'react';
import {
  ActivityIndicator,
  Platform,
  StyleSheet,
  Text,
  View,
} from 'react-native';
import { useNavigation } from '@react-navigation/native';
import MapView, { PROVIDER_GOOGLE } from 'react-native-maps';
import { useStore } from 'zustand';

import { describeError } from '../../api/client';
import { ErrorState } from '../../components/common/ErrorState';
import { CommunityMarker } from '../../components/map/CommunityMarker';
import { CommunityReportCard } from '../../components/map/CommunityReportCard';
import { CommunityReportMarker } from '../../components/map/CommunityReportMarker';
import { MapToggle } from '../../components/map/MapToggle';
import { formatAgo } from '../../domain/format';
import type { MapRegion } from '../../domain/geo';
import type {
  CommunityPet,
  CommunityReport,
  Device,
  Uuid,
} from '../../domain/types';
import { useCommunityPets } from '../../hooks/useCommunityPets';
import { useCommunityReports } from '../../hooks/useCommunityReports';
import { useIsOnline } from '../../hooks/useConnectivity';
import { useDevices, useLatestFixes } from '../../hooks/useDevices';
import { useNow } from '../../hooks/useNow';
import { useVisibleAreas } from '../../hooks/useVisibleAreas';
import type { RootNavigation } from '../../navigation/types';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { usePalette } from '../../ui/theme';

const CAMERA_MS = 500;
/** The first view, about 11 km high: the neighborhood of a pet. */
const HOME_DELTA = 0.1;

const NO_DEVICES: Device[] = [];
const NO_PETS: CommunityPet[] = [];
const NO_REPORTS: CommunityReport[] = [];

export function CommunityMapScreen() {
  const navigation = useNavigation<RootNavigation>();
  const colors = usePalette();
  const now = useNow();
  const online = useIsOnline();
  const [lostOnly, setLostOnly] = useState(false);
  const [selectedId, setSelectedId] = useState<Uuid | null>(null);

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

  const areas = useVisibleAreas(region);
  const petsQuery = useCommunityPets(areas, lostOnly);
  const reportsQuery = useCommunityReports(areas, lostOnly);
  // What the previous filter found stays until the reply: apply the new one.
  const pets = (petsQuery.data?.pets ?? NO_PETS).filter(
    pet => pet.is_lost || !lostOnly,
  );
  const reports = (reportsQuery.data?.reports ?? NO_REPORTS).filter(
    report => report.kind === 'lost' || !lostOnly,
  );
  const lost = pets.filter(pet => pet.is_lost).length;
  const selected = reports.find(({ id }) => id === selectedId);

  const petsFailed = hasFailed(petsQuery, online);
  const reportsFailed = hasFailed(reportsQuery, online);
  const failed = [
    petsFailed ? 'the community pets' : null,
    reportsFailed ? 'the reported dogs' : null,
  ].filter(what => what !== null);
  const loadedPets = petsFailed ? undefined : petsQuery.data;
  const loadedReports = reportsFailed ? undefined : reportsQuery.data;

  const retry = () => {
    if (petsFailed) {
      petsQuery.refetch();
    }
    if (reportsFailed) {
      reportsQuery.refetch();
    }
  };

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
          {reports.map(report => (
            <CommunityReportMarker
              key={report.id}
              report={report}
              selected={report === selected}
              onSelect={setSelectedId}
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
        {selected !== undefined ? (
          <CommunityReportCard
            key={selected.id}
            report={selected}
            now={now}
            onClose={() => setSelectedId(null)}
          />
        ) : (
          <>
            {failed.length === 0 ? null : (
              <ErrorState
                title={`Could not load ${failed.join(' and ')}`}
                reason={describeError(petsQuery.error ?? reportsQuery.error)}
                retrying={petsQuery.isFetching || reportsQuery.isFetching}
                onRetry={retry}
                testID="community-error"
              />
            )}
            {(!petsFailed && loadedPets === undefined) ||
            (!reportsFailed && loadedReports === undefined) ? (
              <ActivityIndicator accessibilityLabel="Loading the community map" />
            ) : null}
            {loadedPets === undefined ? null : (
              <Text style={{ color: colors.text }} testID="community-summary">
                {describePets(pets.length, lost, lostOnly)}
              </Text>
            )}
            {loadedReports === undefined ? null : (
              <Text style={{ color: colors.text }} testID="reports-summary">
                {describeReports(reports)}
              </Text>
            )}
            {loadedPets?.truncated || loadedReports?.truncated ? (
              <Text style={{ color: colors.muted }}>
                Only the latest ones are shown. Zoom in to see the rest.
              </Text>
            ) : null}
            <Button
              label="Report dog"
              onPress={() => navigation.navigate('ReportDog', { region })}
              testID="report-dog"
            />
          </>
        )}
      </View>
    </View>
  );
}

/** Offline, what the previous area had stays on the map: this one has nothing. */
function hasFailed(
  query: { data: unknown; isError: boolean; isPlaceholderData: boolean },
  online: boolean,
): boolean {
  return (
    query.isError ||
    (!online && (query.data === undefined || query.isPlaceholderData))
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

/** `1 lost and 2 found dogs reported in this area` */
function describeReports(reports: readonly CommunityReport[]): string {
  const counts = (['lost', 'found'] as const).flatMap(kind => {
    const count = reports.filter(report => report.kind === kind).length;
    return count === 0 ? [] : [`${count} ${kind}`];
  });
  return counts.length === 0
    ? 'No dogs reported in this area.'
    : `${counts.join(' and ')} ${
        reports.length === 1 ? 'dog' : 'dogs'
      } reported in this area`;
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
