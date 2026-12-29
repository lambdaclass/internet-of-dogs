module.exports = {
  presets: ['module:@react-native/babel-preset'],
  plugins: [
    // Inline build-time configuration (see src/config.ts). Only these
    // variables are read: never widen this to the whole environment.
    [
      'transform-inline-environment-variables',
      {
        include: [
          'API_BASE_URL',
          'WS_BASE_URL',
          'GOOGLE_MAPS_API_KEY',
          'EXPO_PROJECT_ID',
        ],
      },
    ],
  ],
};
