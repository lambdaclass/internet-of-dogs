/** Render a screen inside the app's providers, with test services. */

import React, { type ReactElement } from 'react';
import { act, render } from '@testing-library/react-native';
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

/**
 * Run `change` and wait until the components show it: TanStack Query tells
 * them about cache changes from a `setTimeout` batch.
 */
export function applyToCache(change: () => void) {
  return act(async () => {
    change();
    await new Promise<void>(resolve => {
      setTimeout(resolve, 0);
    });
  });
}
