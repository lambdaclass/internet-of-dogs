/**
 * The community map: other owners' pets in the visible area, as much of them
 * as their owners share, and the lost and found dogs that people reported by
 * hand. It opens around the owner's own pets, goes to the person when they
 * ask, and loads whatever area is then on screen. In between, live events
 * keep both current. Zoomed out, the ones close to each other share a pin.
 */

import React, {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import {
  ActivityIndicator,
  KeyboardAvoidingView,
  Platform,
  StyleSheet,
  Text,
  View,
} from 'react-native';
import { useNavigation } from '@react-navigation/native';
import MapView, {
  Marker,
  PROVIDER_GOOGLE,
  type MapPressEvent,
} from 'react-native-maps';
import { useStore } from 'zustand';

import { describeError } from '../../api/client';
import { ErrorState } from '../../components/common/ErrorState';
import { CenterOnMeButton } from '../../components/map/CenterOnMeButton';
import { ClusterMarker } from '../../components/map/ClusterMarker';
import { CommunityMarker } from '../../components/map/CommunityMarker';
import { CommunityReportCard } from '../../components/map/CommunityReportCard';
import { CommunityReportMarker } from '../../components/map/CommunityReportMarker';
import { MapToggle } from '../../components/map/MapToggle';
import type { UpdateDraft } from '../../components/map/ReportUpdateForm';
import type { MapItem } from '../../domain/community';
import { formatAgo } from '../../domain/format';
import {
  boundsForCoordinates,
  clusterMapItems,
  type Coordinate,
  type MapCluster,
  type MapRegion,
} from '../../domain/geo';
import type {
  CommunityPet,
  CommunityReport,
  CommunityReportDetail,
  Device,
  Uuid,
} from '../../domain/types';
import { useCenterOnMe } from '../../hooks/useCenterOnMe';
import { useCommunityPets } from '../../hooks/useCommunityPets';
import {
  useCommunityReport,
  useCommunityReports,
  useReportsFeed,
} from '../../hooks/useCommunityReports';
import { useIsOnline } from '../../hooks/useConnectivity';
import { useDevices, useLatestFixes } from '../../hooks/useDevices';
import { useNow } from '../../hooks/useNow';
import { useVisibleAreas } from '../../hooks/useVisibleAreas';
import type { RootNavigation } from '../../navigation/types';
import { useServices } from '../../services';
import { Button } from '../../ui/Button';
import { usePalette } from '../../ui/theme';

const CAMERA_MS = 500;
/** About 11 km high: the neighborhood of a pet, or of the person. */
const HOME_DELTA = 0.1;

const neighborhoodOf = ({ latitude, longitude }: Coordinate): MapRegion => ({
  latitude,
  longitude,
  latitudeDelta: HOME_DELTA,
  longitudeDelta: HOME_DELTA,
});

/** The report whose card is open. */
interface Selection {
  id: Uuid;
  /**
   * What is being written about it. The report is kept with it: moving the map
   * to pin a sighting, or the keyboard over it, may take it out of the list.
   */
  writing: { report: CommunityReport; draft: UpdateDraft } | null;
  /**
   * Opened from a link in another report, so it is asked for on its own: it may
   * be far away, over, or left out by `Lost only`.
   */
  linked: boolean;
}

const NO_DEVICES: Device[] = [];
const NO_PETS: CommunityPet[] = [];
const NO_REPORTS: CommunityReport[] = [];

export function CommunityMapScreen() {
  const navigation = useNavigation<RootNavigation>();
  const colors = usePalette();
  const now = useNow();
  const online = useIsOnline();
  const [lostOnly, setLostOnly] = useState(false);
  const [selection, setSelection] = useState<Selection | null>(null);
  const selectReport = useCallback(
    (id: Uuid) =>
      setSelection(current =>
        current?.id === id ? current : { id, writing: null, linked: false },
      ),
    [],
  );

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

  const { userLocationGranted, locating, centerOnMe } = useCenterOnMe(
    coordinate => {
      const around = neighborhoodOf(coordinate);
      positioned.current = true;
      setRegion(around);
      mapRef.current?.animateToRegion(around, CAMERA_MS);
    },
  );

  useReportsFeed();
  const areas = useVisibleAreas(region);
  const petsQuery = useCommunityPets(areas, lostOnly);
  const reportsQuery = useCommunityReports(areas, lostOnly);
  // What the previous filter found stays until the reply: apply the new one.
  const allPets = petsQuery.data?.pets ?? NO_PETS;
  const pets = useMemo(
    () => allPets.filter(pet => pet.is_lost || !lostOnly),
    [allPets, lostOnly],
  );
  const allReports = reportsQuery.data?.reports ?? NO_REPORTS;
  const reports = useMemo(
    () => allReports.filter(report => report.kind === 'lost' || !lostOnly),
    [allReports, lostOnly],
  );
  const selectedId = selection?.id;
  const linkedId = selection?.linked ? selection.id : null;
  const linked = linkedId !== null;
  const linkedQuery = useCommunityReport(linkedId);
  const linkedReport = linkedQuery.data;
  const { clusters, singles } = useMemo(
    () =>
      clusterMapItems<MapItem>(
        [
          ...pets,
          ...reports,
          ...(linkedReport === undefined ||
          reports.some(({ id }) => id === linkedReport.id)
            ? []
            : [linkedReport]),
        ],
        region,
        // The report whose card is open keeps its pin.
        item => 'id' in item && item.id === selectedId,
      ),
    [pets, reports, linkedReport, region, selectedId],
  );
  const zoomIn = useCallback((cluster: MapCluster<MapItem>) => {
    const bounds = boundsForCoordinates(cluster.items);
    if (bounds !== null) {
      positioned.current = true;
      mapRef.current?.animateToRegion(bounds, CAMERA_MS);
    }
  }, []);
  const lost = pets.filter(pet => pet.is_lost).length;
  const selected =
    reports.find(({ id }) => id === selectedId) ??
    selection?.writing?.report ??
    linkedReport;
  /** The linked report that the map still has to go to, once it has loaded. */
  const goingTo = useRef<Uuid | null>(null);
  const openLinkedReport = (id: Uuid) => {
    goingTo.current = id;
    setSelection({ id, writing: null, linked: true });
  };
  useEffect(() => {
    if (linked && selected?.id === goingTo.current) {
      goingTo.current = null;
      positioned.current = true;
      mapRef.current?.animateToRegion(neighborhoodOf(selected), CAMERA_MS);
    }
  }, [linked, selected]);
  const draft = selection?.writing?.draft ?? null;
  const setDraft = (next: UpdateDraft | null) => {
    if (selected !== undefined) {
      setSelection({
        id: selected.id,
        writing: next && { report: selected, draft: next },
        linked,
      });
    }
  };
  const sighting = draft?.kind === 'sighting' ? draft : null;
  const pinSighting = ({ nativeEvent }: MapPressEvent) => {
    if (sighting !== null && nativeEvent.action !== 'marker-press') {
      setDraft({ ...sighting, place: nativeEvent.coordinate });
    }
  };

  const edit = (report: CommunityReportDetail) =>
    navigation.navigate('ReportDog', {
      region: neighborhoodOf(report),
      report,
    });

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
    <KeyboardAvoidingView
      behavior="padding"
      // Not for the keyboard of the form that `Report dog` opens over it.
      enabled={selected !== undefined}
      style={[styles.screen, { backgroundColor: colors.background }]}
    >
      <View style={styles.map}>
        <MapView
          ref={mapRef}
          initialRegion={initialRegion ?? undefined}
          onMapReady={() => setReady(true)}
          onPanDrag={() => {
            positioned.current = true;
          }}
          onPress={pinSighting}
          onRegionChangeComplete={setRegion}
          // Or a tap on a park or a shop of Google's map would not be a press.
          poiClickEnabled={sighting === null}
          // Apple Maps on iOS (the default provider there).
          provider={Platform.OS === 'android' ? PROVIDER_GOOGLE : undefined}
          showsUserLocation={userLocationGranted}
          // Google's own button: `CenterOnMeButton` does the same.
          showsMyLocationButton={false}
          style={StyleSheet.absoluteFill}
          testID="community-map"
          toolbarEnabled={false}
        >
          {singles.map(item =>
            'pet_id' in item ? (
              <CommunityMarker
                key={item.pet_id}
                pet={item}
                age={formatAgo(item.recorded_at, now)}
              />
            ) : (
              <CommunityReportMarker
                key={item.id}
                report={item}
                selected={item === selected}
                onSelect={selectReport}
              />
            ),
          )}
          {clusters.map(cluster => (
            <ClusterMarker
              key={cluster.id}
              cluster={cluster}
              onPress={zoomIn}
            />
          ))}
          {sighting?.place ? (
            <Marker
              accessibilityLabel="Where you saw the dog"
              coordinate={sighting.place}
              testID="sighting-place"
              zIndex={5}
            />
          ) : null}
        </MapView>
        <CenterOnMeButton locating={locating} onPress={centerOnMe} />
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
            draft={draft}
            onDraftChange={setDraft}
            onEdit={edit}
            onSelectReport={openLinkedReport}
            onClose={() => setSelection(null)}
          />
        ) : linked ? (
          <>
            {linkedQuery.isError || !online ? (
              <ErrorState
                title="Could not load the linked report"
                reason={describeError(linkedQuery.error)}
                retrying={linkedQuery.isFetching}
                onRetry={linkedQuery.refetch}
                testID="linked-report-error"
              />
            ) : (
              <ActivityIndicator accessibilityLabel="Loading the linked report" />
            )}
            <Button
              label="Close"
              accessibilityLabel="Close the report"
              variant="secondary"
              onPress={() => setSelection(null)}
              testID="close-report"
            />
          </>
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
    </KeyboardAvoidingView>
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
  return point && neighborhoodOf(point);
}

const styles = StyleSheet.create({
  screen: {
    flex: 1,
  },
  map: {
    flex: 1,
    // To see the pin of a sighting over the keyboard.
    minHeight: 120,
  },
  panel: {
    flexShrink: 1,
    padding: 12,
    gap: 8,
  },
});
