import React, { type ReactElement } from 'react';
import Svg, { Ellipse, G, Path } from 'react-native-svg';

import type { MainTabParamList } from '../navigation/types';

/** Drawn on a 24 x 24 grid: lines in the tab's color, the paw filled with it. */
const SHAPES: Record<keyof MainTabParamList, (color: string) => ReactElement> =
  {
    // A paw.
    Pets: color => (
      <G fill={color} stroke="none">
        <Ellipse cx={4.8} cy={11.2} rx={2} ry={2.6} />
        <Ellipse cx={9.2} cy={6} rx={2.1} ry={2.8} />
        <Ellipse cx={14.8} cy={6} rx={2.1} ry={2.8} />
        <Ellipse cx={19.2} cy={11.2} rx={2} ry={2.6} />
        <Path d="M12 11.2c-2.9 0-5.7 3.2-5.7 6 0 1.9 1.3 3 3 3 1.1 0 1.8-.5 2.7-.5s1.6.5 2.7.5c1.7 0 3-1.1 3-3 0-2.8-2.8-6-5.7-6Z" />
      </G>
    ),
    // A folded map.
    Map: () => (
      <Path d="M9 4 3 6.5V20l6-2.5 6 2.5 6-2.5V4l-6 2.5ZM9 4v13.5M15 6.5V20" />
    ),
    // A bell.
    Alerts: () => (
      <Path d="M6 9.5a6 6 0 0 1 12 0c0 5 2 6.5 2 6.5H4s2-1.5 2-6.5ZM10 19.5a2.2 2.2 0 0 0 4 0" />
    ),
    // Two people.
    Community: () => (
      <Path d="M12.5 8a3.5 3.5 0 1 1-7 0 3.5 3.5 0 0 1 7 0ZM2.5 20c0-3.5 2.9-6 6.5-6s6.5 2.5 6.5 6M15.5 4.7a3.5 3.5 0 0 1 0 6.6M18 14.5c2.1.8 3.5 2.9 3.5 5.5" />
    ),
    // A gear.
    Settings: () => (
      <Path d="M10.3 5 10.6 2.5H13.4L13.7 5 15.8 5.9 17.7 4.3 19.7 6.3 18.1 8.2 19 10.3 21.5 10.6V13.4L19 13.7 18.1 15.8 19.7 17.7 17.7 19.7 15.8 18.1 13.7 19 13.4 21.5H10.6L10.3 19 8.2 18.1 6.3 19.7 4.3 17.7 5.9 15.8 5 13.7 2.5 13.4V10.6L5 10.3 5.9 8.2 4.3 6.3 6.3 4.3 8.2 5.9ZM15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0Z" />
    ),
  };

/** The icon of a tab; its label says the same, so screen readers skip it. */
export function TabIcon({
  name,
  color,
  size,
}: {
  name: keyof MainTabParamList;
  color: string;
  size: number;
}) {
  return (
    <Svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke={color}
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      testID={`tab-icon-${name}`}
    >
      {SHAPES[name](color)}
    </Svg>
  );
}
