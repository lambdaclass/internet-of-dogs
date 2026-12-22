/** Render a screen inside the app's providers, with test services. */

import React, { type ReactElement } from 'react';
import { render } from '@testing-library/react-native';
import { QueryClientProvider } from '@tanstack/react-query';
import { SafeAreaProvider } from 'react-native-safe-area-context';

import { ServicesProvider, type AppServices } from '../src/services';

export function renderWithServices(ui: ReactElement, services: AppServices) {
  return render(
    <SafeAreaProvider>
      <ServicesProvider services={services}>
        <QueryClientProvider client={services.queryClient}>
          {ui}
        </QueryClientProvider>
      </ServicesProvider>
    </SafeAreaProvider>,
  );
}
