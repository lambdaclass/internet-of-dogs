module.exports = {
  preset: '@react-native/jest-preset',
  // Shipped as ES modules, so Babel must transform them too: the preset's
  // own list plus AsyncStorage, React Navigation and its `standard-navigation`,
  // and the hashes of the sign-in's PKCE.
  transformIgnorePatterns: [
    'node_modules/(?!((jest-)?react-native|@react-native(-community|-async-storage)?|@react-navigation|standard-navigation|@noble)/)',
  ],
  setupFiles: ['<rootDir>/jest.setup.js'],
  testPathIgnorePatterns: [
    '/node_modules/',
    '<rootDir>/android/',
    '<rootDir>/ios/',
  ],
};
