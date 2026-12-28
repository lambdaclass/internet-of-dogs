import React, { memo } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import { Marker } from 'react-native-maps';

import { isLostItem, type MapItem } from '../../domain/community';
import type { MapCluster } from '../../domain/geo';
import { useTracksViewChanges } from './useTracksViewChanges';

/** Like a lost pet's pin when somebody in it is lost, otherwise neutral. */
const LOST_COLOR = '#dc2626';
const COLOR = '#334155';
const CENTER = { x: 0.5, y: 0.5 };

export interface ClusterMarkerProps {
  /** Must keep its identity while unchanged: the marker is memoized. */
  cluster: MapCluster<MapItem>;
  /** Must be stable, like `cluster`. */
  onPress: (cluster: MapCluster<MapItem>) => void;
}

/**
 * Pets and reported dogs too close to each other to be shown apart: a circle
 * that says how many. Pressing it is the way to see them.
 */
export const ClusterMarker = memo(function ClusterMarkerView({
  cluster,
  onPress,
}: ClusterMarkerProps) {
  const count = cluster.items.length;
  const lost = cluster.items.filter(isLostItem).length;
  const color = lost > 0 ? LOST_COLOR : COLOR;
  const tracksViewChanges = useTracksViewChanges(`${count}|${color}`);

  return (
    <Marker
      accessibilityLabel={`${count} pets and reported dogs here${
        lost > 0 ? `, ${lost} lost` : ''
      }. Zoom in to see them`}
      anchor={CENTER}
      coordinate={cluster.coordinate}
      identifier={cluster.id}
      onPress={() => onPress(cluster)}
      testID="community-cluster"
      tracksViewChanges={tracksViewChanges}
      zIndex={lost > 0 ? 3 : 2}
    >
      {/* Not collapsed, for the same reason as `LabeledPin`. */}
      <View
        collapsable={false}
        style={[styles.circle, { backgroundColor: color }]}
      >
        <Text style={styles.count}>{count}</Text>
      </View>
    </Marker>
  );
});

const styles = StyleSheet.create({
  circle: {
    width: 44,
    height: 44,
    borderRadius: 22,
    borderWidth: 3,
    borderColor: '#ffffff',
    alignItems: 'center',
    justifyContent: 'center',
  },
  count: {
    color: '#ffffff',
    fontSize: 15,
    fontWeight: '800',
  },
});
