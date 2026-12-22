/* global jest */
// Native safe-area insets are not available under Jest; use the library's mock
// (fixed insets, children rendered immediately).
jest.mock(
  'react-native-safe-area-context',
  () => require('react-native-safe-area-context/jest/mock').default,
);
